//! brother-dcpt530dw-setup — a CUPS queue, with Brother's driver, for every
//! Brother DCP-T530DW that CUPS sees on USB and has none yet. Run by udev when
//! one is plugged in (brother-dcpt530dw-setup.service) and fine to run by hand:
//!
//!   sudo brother-dcpt530dw-setup
//!
//! The queue is local only (not shared), its paper A4 unless the system's
//! locale is a Letter one, and it becomes the default printer when there is none.
use std::fs::File;
use std::time::Duration;

use crate::{cmd, files, util};

const PPD: &str = "/usr/share/cups/model/Brother/brother_dcpt530dw_printer_en.ppd";
const QUEUE: &str = "Brother_DCP-T530DW";

fn log(line: &str) {
    cmd::ok(&["logger", "-t", "brother-dcpt530dw", "--", line]);
    eprintln!("{line}");
}

/// The DCP-T530DWs in `lpinfo -v` ("direct usb://Brother/DCP-T530DW?serial=E8…";
/// the model may also come without its hyphen). A URI never holds spaces.
fn uris(lpinfo: &str) -> Vec<&str> {
    let ours = |uri: &&str| {
        let model = uri.strip_prefix("usb://Brother/DCP").map(|m| m.strip_prefix('-').unwrap_or(m));
        model.and_then(|m| m.strip_prefix("T530DW")).is_some_and(|rest| rest.is_empty() || rest.starts_with(['?', '/']))
    };
    lpinfo.lines().filter_map(|l| l.split_whitespace().nth(1)).filter(ours).collect()
}

fn paper(lang: &str) -> &'static str {
    if ["en_US", "en_CA", "es_MX", "fr_CA", "en_PH", "es_US"].iter().any(|l| lang.starts_with(l)) { "Letter" } else { "A4" }
}

/// Does `lpstat -v` name this very URI? (A whole word: a longer one may begin the same.)
fn queued(queues: &str, uri: &str) -> bool { queues.split_whitespace().any(|word| word == uri) }

/// lpstat in C's words, whatever the system speaks.
fn lpstat(what: &str) -> String { cmd::out(&["env", "LC_ALL=C", "lpstat", what]) }

pub fn main(_: &[String]) -> i32 {
    if !cmd::is_root() {
        eprintln!("run as root: sudo brother-dcpt530dw-setup");
        return 1;
    }
    let ppd = cmd::env_or("BROTHER_DCPT530DW_PPD", PPD);
    if !cmd::have("lpinfo") || File::open(&ppd).is_err() {
        log("CUPS or the driver's PPD is missing");
        return 1;
    }

    cmd::ok(&["systemctl", "start", "cups.service"]);
    for _ in 0..40 {
        if cmd::ok(&["lpstat", "-r"]) { break; }
        cmd::sleep(0.25);
    }

    let seen = util::run_for(&["lpinfo", "--include-schemes", "usb", "-v"], Duration::from_secs(60));
    let found = uris(&seen);
    if found.is_empty() {
        log("no DCP-T530DW on USB");
        return 0;
    }

    let paper = paper(&files::setting("/etc/locale.conf", "LANG").unwrap_or_default());
    let mut queues = lpstat("-v");
    for uri in found {
        if queued(&queues, uri) {
            log(&format!("already set up: {uri}"));
            continue;
        }
        let (mut name, mut n) = (QUEUE.to_string(), 1);
        while cmd::ok(&["lpstat", "-p", &name]) {
            n += 1;
            name = format!("{QUEUE}_{n}");
        }
        let size = format!("PageSize={paper}");
        let add = ["lpadmin", "-p", &name, "-E", "-v", uri, "-P", &ppd, "-D", "Brother DCP-T530DW", "-L", "USB",
                   "-o", "printer-is-shared=false", "-o", &size];
        if cmd::run(&add) == 0 {
            if !lpstat("-d").contains("system default destination:") { cmd::run(&["lpadmin", "-d", &name]); }
            log(&format!("printer added: {name} ({uri}, {paper})"));
            queues = lpstat("-v");
        } else {
            log(&format!("lpadmin couldn't add {uri}"));
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_dcp_t530dw_on_usb_is_picked() {
        let seen = "network ipp\n\
                    direct usb://Brother/DCP-T530DW?serial=E80000001\n\
                    direct usb://Brother/DCPT530DW\n\
                    direct usb://Brother/DCP-T530DW/x\n\
                    direct usb://Brother/DCP-T530DWX?serial=1\n\
                    direct usb://Brother/HL-L2350DW%20series?serial=X1\n\
                    direct usb://Other/DCP-T530DW\n";
        assert_eq!(uris(seen), ["usb://Brother/DCP-T530DW?serial=E80000001", "usb://Brother/DCPT530DW", "usb://Brother/DCP-T530DW/x"]);
        assert!(uris("").is_empty());
    }

    #[test]
    fn letter_only_where_letter_is_used() {
        assert_eq!(["en_US.UTF-8", "fr_CA.UTF-8", "es_MX", "en_GB.UTF-8", "bg_BG.UTF-8", ""].map(paper),
                   ["Letter", "Letter", "Letter", "A4", "A4", "A4"]);
    }

    #[test]
    fn set_up_means_this_very_uri() {
        let queues = "device for Brother_DCP-T530DW: usb://Brother/DCP-T530DW?serial=E800000012\n";
        assert!(queued(queues, "usb://Brother/DCP-T530DW?serial=E800000012"));
        assert!(!queued(queues, "usb://Brother/DCP-T530DW?serial=E80000001") && !queued("", "usb://Brother/DCP-T530DW"));
    }
}
