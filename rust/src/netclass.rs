//! Network trust — "is this a safe network?"
//!
//! Memory is the source of truth: once you've judged a network, that's it. A
//! first-time network gets a safe heuristic (open Wi-Fi = untrusted), and the
//! person — or, unattended, the safe default — decides.
//!
//!   trusted    known-good; do nothing
//!   untrusted  known-bad, or open/public: the VPN comes up, no questions
//!   unknown    never seen, but encrypted: ask

use crate::memory;

pub fn classify(ssid: Option<&str>, bssid: Option<&str>, security: Option<&str>) -> (&'static str, String) {
    match memory::network_trust(ssid, bssid) {
        Ok(Some(t)) if t == "trusted" => return ("trusted", "you trusted this network before".into()),
        Ok(Some(t)) if t == "untrusted" || t == "blocked" => return ("untrusted", format!("you marked this network {t} before")),
        Ok(_) => {}
        // no memory to ask: nothing is known to be good
        Err(e) => return ("untrusted", format!("can't look it up ({e}) — treated as untrusted")),
    }
    judge(ssid, security)
}

fn judge(ssid: Option<&str>, security: Option<&str>) -> (&'static str, String) {
    let sec = security.unwrap_or("").trim().to_lowercase();
    if sec == "wired" {
        // Zero trust: a cable proves nothing about who's on the other end
        // (hotel, office, someone's switch). Unknown until you trust it.
        if ssid == Some("wired:unknown") {
            return ("untrusted", "wired network whose router can't be identified — can't be trusted".into());
        }
        return ("unknown", "first time on this wired network".into());
    }
    if matches!(sec.as_str(), "" | "none" | "open" | "--") {
        return ("untrusted", "open network with no encryption — high risk".into());
    }
    ("unknown", "first time on this network".into())
}

#[cfg(test)]
mod tests {
    use super::judge;

    #[test]
    fn fails_safe_on_open_networks_and_cables() {
        for open in [None, Some(""), Some("open"), Some("None"), Some("--"), Some(" OPEN ")] {
            assert_eq!(judge(Some("Cafe"), open).0, "untrusted", "{open:?}");
        }
        assert_eq!(judge(Some("Cafe"), Some("WPA2")).0, "unknown");
        assert_eq!(judge(Some("wired:aa:bb:cc:dd:ee:ff"), Some("wired")).0, "unknown");
        assert_eq!(judge(Some("wired:unknown"), Some("wired")).0, "untrusted");
    }
}
