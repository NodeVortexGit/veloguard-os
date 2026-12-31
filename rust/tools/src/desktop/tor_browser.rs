//! veloguard-tor-browser — the Tor Browser on ARM. Arch's torbrowser-launcher only
//! fetches the x86_64 one, so there this answers to its name (its menu entry stays
//! as it is): the Tor Project's own build for this processor, checked against their
//! signing key, into your home. It keeps itself up to date from then on.
//!   veloguard-tor-browser [URL…]
use std::env::consts::ARCH;
use std::path::Path;

use crate::{cmd, files, util};

const RELEASE: &str = "https://aus1.torproject.org/torbrowser/update_3/release";
const FROM: &str = "https://dist.torproject.org/torbrowser/";
/// "Tor Browser Developers (signing key)", as torbrowser-launcher pins it, and where
/// the Tor Project publishes its current subkeys.
const SIGNER: &str = "EF6E286DDA85EA2A4BA7DE684E2C6E8793298290";
const KEY: &str = "https://openpgpkey.torproject.org/.well-known/openpgpkey/torproject.org/hu/kounek7zrdx745qydx6p59t9mqjpuhdf";

pub fn main(args: &[String]) -> i32 {
    let place = util::home().join(".local/share/torbrowser/tbb").join(ARCH);
    let start = place.join("tor-browser/Browser/start-tor-browser");
    if !start.is_file() {
        // (the lock: a second click while the first still loads)
        let lock = std::fs::create_dir_all(&place).ok().and_then(|()| files::lock(place.join(".lock"), false));
        let Some(_lock) = lock else { return tell("It's still being fetched. It opens by itself.", 0) };
        tell("Fetching it from the Tor Project (about 140 MB). It opens by itself.", 0);
        if let Err(why) = fetch(&place) { return tell(&format!("Not installed: {why}."), 1); }
    }
    let mut argv = vec![start.to_string_lossy().into_owned(), "--detach".into()];
    argv.extend(args.iter().filter(|a| !a.starts_with('-')).cloned());
    cmd::exec(&argv)
}

fn tell(what: &str, code: i32) -> i32 {
    println!("{what}");
    cmd::notify("Tor Browser", what);
    code
}

fn fetch(place: &Path) -> Result<(), String> {
    let temp = files::Temp::folder_in(place, ".tor-").map_err(|e| e.to_string())?;
    let at = |name: &str| format!("{}/{name}", temp.path().display());
    let load = |url: &str, name: &str| {
        match cmd::run(&["curl", "-fsSL", "--proto", "=https", "--retry", "3", "--connect-timeout", "20", "-o", &at(name), url]) {
            0 => Ok(()),
            _ => Err(format!("{} didn't deliver it", url.split('/').nth(2).unwrap_or(url))),
        }
    };
    load(&format!("{RELEASE}/download-linux-{ARCH}.json"), "release")?;
    let url = binary(&files::read(at("release"))).ok_or("the Tor Project names no build for this processor")?;
    load(KEY, "key")?;
    load(&format!("{url}.asc"), "signature")?;
    load(&url, "archive")?;
    // (a keyring of its own: yours isn't asked or changed)
    let gpg = |what: &[&str]| cmd::out(&[&["gpg", "--batch", "--quiet", "--status-fd", "1", "--homedir", &at("")], what].concat());
    gpg(&["--import", &at("key")]);
    if !signed(&gpg(&["--verify", &at("signature"), &at("archive")])) { return Err("the download isn't signed by the Tor Project".into()); }
    if cmd::run(&["tar", "-xJf", &at("archive"), "-C", &at("")]) != 0 { return Err("the archive can't be unpacked".into()); }
    std::fs::rename(at("tor-browser"), place.join("tor-browser")).map_err(|e| e.to_string())
}

/// The release record's download, if it's one of theirs.
fn binary(record: &str) -> Option<String> {
    let record: serde_json::Value = serde_json::from_str(record).ok()?;
    record["binary"].as_str().filter(|url| url.starts_with(FROM) && url.ends_with(".tar.xz")).map(String::from)
}

/// gpg's status lines: a good signature, by a subkey of the Tor Project's key.
fn signed(status: &str) -> bool {
    let has = |what: &str, last: &str| {
        status.lines().filter_map(|l| l.strip_prefix("[GNUPG:] ")).any(|l| l.starts_with(what) && l.ends_with(last))
    };
    has("GOODSIG ", "") && has("VALIDSIG ", &format!(" {SIGNER}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_tor_projects_signature_counts() {
        let status = |good: &str, primary: &str| {
            format!("[GNUPG:] NEWSIG\n[GNUPG:] {good} 316C1FACD62D07D9 Tor Browser Developers\n\
                     [GNUPG:] VALIDSIG 022DA248432D2A0E0F54E65E316C1FACD62D07D9 2026-12-08 1796731131 0 4 0 1 10 00 {primary}\n")
        };
        assert!(signed(&status("GOODSIG", SIGNER)));
        for bad in [status("BADSIG", SIGNER), status("EXPKEYSIG", SIGNER), status("REVKEYSIG", SIGNER),
                    status("GOODSIG", "022DA248432D2A0E0F54E65E316C1FACD62D07D9"), String::new()] {
            assert!(!signed(&bad), "{bad}");
        }
    }

    #[test]
    fn the_record_names_the_download() {
        let url = format!("{FROM}16.0.4/tor-browser-linux-aarch64-16.0.4.tar.xz");
        assert_eq!(binary(&format!(r#"{{"binary": "{url}", "version": "16.0.4"}}"#)), Some(url));
        for bad in ["", "{}", r#"{"binary": "https://example.org/a.tar.xz"}"#, r#"{"binary": 1}"#] { assert_eq!(binary(bad), None, "{bad}"); }
    }
}
