//! veloguard-close-workspace — close every window on the current workspace
//! (Super+Q, from Clean Config). Closes politely (apps can still ask to save).
//!
//! veloguard-switch-layout — next keyboard layout (us → bg phonetic → jp, from
//! Clean Config); Japanese input (fcitx5 + Mozc) is on only for jp. Super+Space.
//! Works on every desktop: veloguard-session knows how each one switches.
use serde_json::Value;

use crate::cmd;

pub fn switch_layout(_: &[String]) -> i32 { cmd::exec(&["veloguard-session", "layout", "next"]) }

/// What `hyprctl WHAT -j` answers; Err with the exit code to end on.
fn hyprctl(what: &str) -> Result<Value, i32> {
    let (rc, text) = cmd::get(&["hyprctl", what, "-j"]);
    let value = serde_json::from_str(&text);
    match (rc, value) {
        (0, Ok(v)) => Ok(v),
        (rc, Err(_)) if !text.is_empty() || rc == 0 => {
            eprintln!("veloguard-close-workspace: hyprctl {what} did not answer with JSON");
            Err(5)
        }
        (rc, _) => {
            if rc == 127 { eprintln!("hyprctl: command not found"); }
            Err(rc)
        }
    }
}

fn on_workspace(clients: &Value, ws: &Value) -> Vec<String> {
    let windows = clients.as_array().map_or(&[][..], Vec::as_slice);
    let address = |w: &Value| w["address"].as_str().map_or_else(|| w["address"].to_string(), str::to_string);
    windows.iter().filter(|w| w["workspace"]["id"] == *ws).map(address)
        .filter(|a| a.strip_prefix("0x").is_some_and(|h| !h.is_empty() && h.bytes().all(|b| b.is_ascii_hexdigit()))).collect()
}

pub fn close(_: &[String]) -> i32 {
    let answered = hyprctl("activeworkspace").and_then(|ws| Ok((ws["id"].clone(), hyprctl("clients")?)));
    let (ws, clients) = match answered {
        Ok(a) => a,
        Err(rc) => return rc,
    };
    for address in on_workspace(&clients, &ws) {
        let window = format!("address:{address}");
        // (Lua since Hyprland 0.57, see hypr.rs; the old form before that)
        if super::hypr::dispatch(&format!("hl.dsp.window.close({{ window = \"{window}\" }})")) { continue; }
        let rc = super::redirected(&["hyprctl", "dispatch", "closewindow", &window], true, false);
        if rc != 0 { return rc; }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_this_workspace_is_closed() {
        let clients = json!([{"address": "0x1", "workspace": {"id": 2}}, {"address": "0x2", "workspace": {"id": 3}}, {"address": "0x3", "workspace": {"id": 2}}]);
        assert_eq!(on_workspace(&clients, &json!(2)), ["0x1", "0x3"]);
        assert!(on_workspace(&clients, &json!(null)).is_empty());
    }
}
