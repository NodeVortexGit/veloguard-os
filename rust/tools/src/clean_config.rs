//! veloguard-clean-config-buttons — fit VeloGuard's own buttons into Clean
//! Config's quick panel, and change nothing else.
//!
//! Clean Config (NodeVortex's Clean_Config_Hyperland) is installed as published:
//! its island, its look, its keys. What it can't have on its own are the
//! buttons only VeloGuard has, so they go where Clean Config keeps its
//! controls — the quick panel the island expands into (Meta, or a click on the
//! pill), in the card with Focus and Airplane, drawn with that card's own
//! toggle and pill styles (clean_config_buttons.qml):
//!
//!     [ VPN ] [ Trusted ]                 two more toggles, like Focus / Airplane
//!     (Guard)  (AI agent)  (AI 42%)       pills, like the Galaxy Buds actions
//!
//! One block is inserted into modules/bar/island/FullScreen.qml of the
//! installed shell (/etc/xdg/quickshell/caelestia), right after the Focus /
//! Airplane row; nothing in the file is changed or removed. Idempotent. If a
//! future Clean Config moves that row, the insertion point isn't found and the
//! shell stays exactly as published (exit 0, a note in the log).
//!
//!   veloguard-clean-config-buttons [SHELL_DIR]
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use crate::util::write_atomic;

const MARKER: &str = "VeloGuard (added by VeloGuardOS";
const BLOCK: &str = include_str!("clean_config_buttons.qml");

/// Where the Focus / Airplane row closes: (just past that line, its indent).
fn after_the_row(src: &str) -> Option<(usize, &str)> {
    let mut at = 0;
    let lines: Vec<(usize, &str)> = src.split_inclusive('\n').map(|l| { let s = at; at += l.len(); (s, l) }).collect();
    let indent = |l: &'_ str| l.len() - l.trim_start_matches([' ', '\t']).len();
    let toggle = |l: &str| l.trim() == "QuickToggle {";
    for (i, (_, open)) in lines.iter().enumerate().filter(|(_, (_, l))| toggle(l)) {
        for (j, (_, l)) in lines.iter().enumerate().skip(i + 1) {
            if toggle(l) {
                break;
            }
            if l.trim() != "onToggled: Airplane.toggle()" {
                continue;
            }
            // the toggle's own closing brace, then its row's
            let (Some((_, close)), Some((start, row))) = (lines.get(j + 1), lines.get(j + 2)) else { return None };
            if close.trim() == "}" && close[..indent(close)] == open[..indent(open)] && row.trim() == "}" && row.ends_with('\n') {
                return Some((start + row.len(), &row[..indent(row)]));
            }
            break;
        }
    }
    None
}

/// The file with the block in it; None when the row isn't where it was.
fn with_buttons(src: &str) -> Option<String> {
    let (at, indent) = after_the_row(src)?;
    let block: String = BLOCK.lines().map(|l| if l.trim().is_empty() { "\n".into() } else { format!("{indent}{l}\n") }).collect();
    Some(format!("{}\n{block}{}", &src[..at], &src[at..]))
}

pub fn main(args: &[String]) -> i32 {
    let shell = args.first().map_or("/etc/xdg/quickshell/caelestia", String::as_str);
    let path = Path::new(shell).join("modules/bar/island/FullScreen.qml");
    let say = |s: &str| println!("[clean-config] VeloGuard buttons{s}");
    let src = match std::fs::read_to_string(&path) {
        Ok(s) => s,
        Err(e) => {
            say(&format!(": {} not readable ({e}) — skipped", path.display()));
            return 0;
        }
    };
    if src.contains(MARKER) {
        say(": already in the quick panel");
        return 0;
    }
    let Some(out) = with_buttons(&src) else {
        say(": the Focus / Airplane row moved in this Clean Config — quick panel left exactly as published (the guard menu: veloguard-guard-menu)");
        return 0;
    };
    let mode = std::fs::metadata(&path).map_or(0o644, |m| m.permissions().mode() & 0o7777);
    if let Err(e) = write_atomic(&path, &out, mode) {
        eprintln!("[clean-config] VeloGuard buttons: {}: {e}", path.display());
        return 1;
    }
    say(" added to the quick panel (VPN, Trusted, Guard, AI agent, AI usage)");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANEL: &str = "Card {\n    RowLayout {\n        QuickToggle {\n            icon: \"focus\"\n            onToggled: Focus.toggle()\n        }\n\n        QuickToggle {\n            icon: \"plane\"\n            onToggled: Airplane.toggle()\n        }\n    }\n    Rest {}\n}\n";

    #[test]
    fn the_block_is_balanced() {
        assert_eq!(BLOCK.matches('{').count(), BLOCK.matches('}').count());
        assert!(BLOCK.contains(MARKER));
    }

    #[test]
    fn right_after_the_row_and_nothing_else_changes() {
        let out = with_buttons(PANEL).unwrap();
        let (before, rest) = out.split_once("\n    // ── VeloGuard").unwrap();
        assert!(before.ends_with("onToggled: Airplane.toggle()\n        }\n    }\n"));
        assert!(rest.ends_with("// ── end VeloGuard ──\n    Rest {}\n}\n"));
        assert_eq!(out.len(), PANEL.len() + 1 + BLOCK.lines().map(|l| if l.trim().is_empty() { 1 } else { l.len() + 5 }).sum::<usize>());
    }

    #[test]
    fn a_row_that_moved_is_left_alone() {
        assert!(with_buttons(&PANEL.replace("Airplane.toggle()", "Airplane.flip()")).is_none());
        assert!(with_buttons(&PANEL.replace("Airplane.toggle()\n        }\n", "Airplane.toggle()\n            x: 1\n        }\n")).is_none());
    }
}
