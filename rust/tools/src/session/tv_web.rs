//! veloguard-tv-web tv URL | web [URL] — a browser made for a remote, full
//! screen (VeloGuard TV's YouTube and Web cards).
//!
//!   tv   a site's own TV interface (YouTube serves it to TV browsers only, so
//!        this one says it is a TV)
//!   web  the ordinary web: a search page, and the arrows jump from link to
//!        link (Chromium's spatial navigation), OK follows one
//!
//! Its own profile, apart from the desktop's browser. https only.
use crate::{cmd, util};

const TV_AGENT: &str = "--user-agent=Mozilla/5.0 (SMART-TV; Linux; Tizen 7.0) AppleWebKit/537.36 (KHTML, like Gecko) 108.0.5359.1/7.0 TV Safari/537.36";

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map(String::as_str).filter(|a| !a.is_empty());
    let mode = arg(0).unwrap_or("tv");
    let (url, extra): (_, &[&str]) = match mode {
        "tv" => (arg(1).unwrap_or("https://www.youtube.com/tv"), &[TV_AGENT]),
        "web" => (arg(1).unwrap_or("https://duckduckgo.com/"), &["--enable-spatial-navigation", "--force-device-scale-factor=1.5"]),
        _ => {
            eprintln!("usage: veloguard-tv-web tv URL | web [URL]");
            return 2;
        }
    };
    if !url.starts_with("https://") {
        eprintln!("veloguard-tv-web: https URLs only");
        return 2;
    }
    let Some(browser) = ["chromium", "brave", "google-chrome-stable"].into_iter().find_map(util::which) else {
        cmd::run(&["notify-send", "VeloGuard TV", "No browser on this machine"]);
        return 1;
    };
    let config = cmd::env("XDG_CONFIG_HOME").unwrap_or_else(|| format!("{}/.config", cmd::env_or("HOME", "")));
    let profile = format!("--user-data-dir={config}/veloguard-tv-{mode}");
    // A TV logs in by itself, so no keyring was ever unlocked — the browser would
    // open a desktop dialog asking to invent a keyring password, which a remote
    // can't answer: it keeps its own store in its own profile instead.
    let fixed = ["--kiosk", "--ozone-platform-hint=auto", "--noerrdialogs", "--disable-session-crashed-bubble", "--no-first-run",
                 "--password-store=basic", &profile];
    cmd::exec(&[&[browser.to_string_lossy().as_ref()], &fixed[..], extra, &[url]].concat())
}
