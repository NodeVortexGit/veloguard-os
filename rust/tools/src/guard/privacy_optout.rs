//! veloguard-privacy-optout — automated data-broker opt-out, for the user's OWN
//! data only: GDPR/CCPA-style deletion requests on a 12h timer. Safe to run
//! unconfigured: it does nothing until identity and broker list are there.
//!
//!   identity file (0600):  /etc/veloguard/privacy/identity      -> EMAIL=you@x.com
//!   broker endpoints:      /etc/veloguard/privacy/brokers.list  -> name<TAB>url
//!   log (redacted):        /var/log/veloguard/privacy-optout.log
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use crate::{cmd, files, util};

/// The line's EMAIL=…, quoted or not; nothing else may follow. Read, never
/// sourced: this runs as root on a timer.
fn email_line(line: &str) -> Option<&str> {
    let quote = ['"', '\''];
    let v = line.trim_start().strip_prefix("EMAIL=")?;
    let v = v.strip_prefix(quote).unwrap_or(v);
    let end = v.find(|c: char| c.is_whitespace() || quote.contains(&c)).unwrap_or(v.len());
    let rest = &v[end..];
    rest.strip_prefix(quote).unwrap_or(rest).trim().is_empty().then_some(&v[..end])
}

/// (name, url) of each broker: "Name<TAB>https://endpoint", # starts a comment.
fn brokers(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|l| {
        let l = l.trim_matches('\t');
        let (name, url) = l.split_once('\t').unwrap_or((l, ""));
        (!name.is_empty() && !name.starts_with('#')).then(|| (name, url.trim_start_matches('\t')))
    })
}

struct Log(String);

impl Log {
    /// `date -Is` and the message.
    fn line(&self, message: &str) {
        let mut stamp = util::local_time(util::now(), "%Y-%m-%dT%H:%M:%S%z");
        if stamp.len() > 2 { stamp.insert(stamp.len() - 2, ':'); }
        let r = std::fs::OpenOptions::new().append(true).create(true).open(&self.0).and_then(|mut f| writeln!(f, "{stamp} {message}"));
        if let Err(e) = r { eprintln!("veloguard-privacy-optout: {}: {e}", self.0); }
    }
}

pub fn main(_: &[String]) -> i32 {
    let dir = cmd::env_or("VELOGUARD_PRIVACY_DIR", "/etc/veloguard/privacy");
    let (identity, list) = (format!("{dir}/identity"), format!("{dir}/brokers.list"));
    let log = Log(cmd::env_or("VELOGUARD_PRIVACY_LOG", "/var/log/veloguard/privacy-optout.log"));
    if let Some(folder) = Path::new(&log.0).parent() { let _ = std::fs::create_dir_all(folder); }

    // not configured yet: nothing to do (keeps the timer quiet by default)
    if !Path::new(&identity).is_file() || !Path::new(&list).is_file() {
        log.line("not configured; skipping");
        return 0;
    }
    // root's and 0600 only: not leaked through loose rights, not rewritten by another account
    let perm = std::fs::symlink_metadata(&identity).map_or_else(|_| "000 -1".into(), |m| format!("{:o} {}", m.mode() & 0o7777, m.uid()));
    if perm != "600 0" {
        log.line(&format!("REFUSED: {identity} must be mode 600 owned by root (is: {perm})"));
        return 1;
    }
    let text = files::read(&identity);
    let email = text.lines().find_map(email_line).unwrap_or("");
    if email.is_empty() {
        log.line("no EMAIL in identity; skipping");
        return 0;
    }
    if !cmd::ok(&["curl", "-sf", "--max-time", "8", "-o", "/dev/null", "https://www.cloudflare.com/cdn-cgi/trace"]) {
        log.line("offline; will retry next run");
        return 0;
    }
    let (mut ok, mut fail) = (0, 0);
    let text = files::read(&list);
    for (name, url) in brokers(&text) {
        // the request carries the user's email: never over cleartext HTTP
        if !url.starts_with("https://") {
            log.line(&format!("SKIP {name} (not https)"));
            fail += 1;
            continue;
        }
        // (the address on curl's input: a command line can be read by any process)
        let (_, code) = cmd::feed(&["curl", "-s", "-o", "/dev/null", "-w", "%{http_code}", "--max-time", "20", "-X", "POST",
                                    "--data-urlencode", "email@-", "--data-urlencode", "request=opt-out-and-delete", url], email.as_bytes());
        if code.parse::<u32>().is_ok_and(|c| (200..400).contains(&c)) {
            log.line(&format!("OK   {name} (HTTP {code})"));
            ok += 1;
        } else {
            log.line(&format!("FAIL {name} (HTTP {})", if code.is_empty() { "err" } else { &code }));
            fail += 1;
        }
    }
    // the email is never written to the log
    let listed = text.lines().filter(|l| !l.trim_start().is_empty() && !l.trim_start().starts_with('#')).count();
    log.line(&format!("run complete: {ok} ok, {fail} failed across {listed} brokers"));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_is_read_not_run() {
        let got = |l| email_line(l).unwrap_or("-");
        assert_eq!([got("EMAIL=a@b.c"), got("  EMAIL=\"a@b.c\"  "), got("EMAIL='a@b.c'"), got("EMAIL=")], ["a@b.c", "a@b.c", "a@b.c", ""]);
        assert_eq!([got("EMAIL=a b"), got("EMAIL=a; reboot"), got("#EMAIL=a"), got("EMAIL=\"\"x")], ["-", "-", "-", "-"]);
        let list = "# x\n\nA\thttps://a\n\tB\t\thttps://b\nC";
        assert_eq!(brokers(list).collect::<Vec<_>>(), [("A", "https://a"), ("B", "https://b"), ("C", "")]);
    }
}
