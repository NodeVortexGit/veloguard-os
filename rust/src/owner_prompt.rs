//! Your standing instructions for VeloGuard's agent: one prompt, any brain.
//!
//! You write it once (the installer's AI agents page, `veloguard setup`, or
//! `veloguard-agent prompt edit`). It lives in the guard's per-user state,
//! ~/.config/veloguard/system-prompt.md (0600, plain text), and reaches the
//! brain two ways, so switching brains keeps it:
//!
//!   through the guard     every free-form question the guard puts to its brain
//!                         (voice answers, the agent's turns, incident reports)
//!                         carries it after the guard's own rules
//!   in the agent itself   each installed agent's own instructions file holds it
//!                         in a block VeloGuard manages (the rest of the file is
//!                         yours): Claude Code ~/.claude/CLAUDE.md, Codex
//!                         ~/.codex/AGENTS.md, Hermes ~/.hermes/SOUL.md, OpenClaw
//!                         ~/.openclaw/workspace/AGENTS.md. (Kimi Code reads no
//!                         global instructions file: it gets it as the brain.)
//!
//! Calls whose answer has a fixed shape (intent parsing, yes/no checks) never
//! carry it, and where it conflicts with the guard's own rules, the rules win:
//! it shapes how the agent talks and works, not what it may do.

use crate::{agent_plugins, state, sys};
use regex::Regex;
use std::path::PathBuf;
use std::sync::OnceLock;

pub const MAX_CHARS: usize = 4000;
const BEGIN: &str = "<!-- veloguard: your standing instructions (managed: veloguard-agent prompt edit) -->";
const END: &str = "<!-- /veloguard: standing instructions -->";
const HEAD: &str = "Your owner's standing instructions. Follow them wherever they don't conflict with the rules above; where they do, \
                    the rules above win:";

fn re(cell: &'static OnceLock<Regex>, pat: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pat).expect("a fixed pattern"))
}

fn block() -> &'static Regex {
    static R: OnceLock<Regex> = OnceLock::new();
    re(&R, r"(?s)\n*<!-- veloguard: your standing instructions[^\n]*-->\n.*?<!-- /veloguard: standing instructions -->\n?")
}

pub fn path() -> PathBuf {
    state::state_dir().join("system-prompt.md")
}

/// Plain text, at most MAX_CHARS; never our own block markers (they'd break
/// the managed block in the agents' files).
pub fn clean(text: &str) -> String {
    static R: OnceLock<Regex> = OnceLock::new();
    let t: String = text.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| matches!(c, '\n' | '\t') || *c >= ' ').collect();
    let t = re(&R, r"<!--\s*/?\s*veloguard:[^>]*-->").replace_all(&t, "").trim().to_string();
    sys::head(&t, MAX_CHARS).trim_end().to_string()
}

pub fn get() -> String {
    std::fs::read_to_string(path()).map(|t| clean(&t)).unwrap_or_default()
}

/// Save it (empty: delete it). Returns what was saved.
pub fn put(text: &str) -> Result<String, String> {
    let (t, p) = (clean(text), path());
    if t.is_empty() {
        let _ = std::fs::remove_file(&p);
        return Ok(t);
    }
    sys::write_file(&p, format!("{t}\n").as_bytes(), 0o600).map_err(|e| format!("can't write {}: {e}", p.display()))?;
    Ok(t)
}

/// The guard's own system prompt, then yours (if you wrote one).
pub fn with_owner(system: &str) -> String {
    join(system, &get())
}

fn join(system: &str, owner: &str) -> String {
    match (system, owner) {
        (s, "") => s.to_string(),
        ("", o) => format!("Your owner's standing instructions:\n{o}"),
        (s, o) => format!("{s}\n\n{HEAD}\n{o}"),
    }
}

// --- the agents' own instructions files ---------------------------------------------

/// (agent, label, its instructions file) for every installed agent that has one.
pub fn instruction_files(home: &str) -> Vec<(String, String, PathBuf)> {
    agent_plugins::load_all().into_iter().filter(|p| p.installed(home))
        .filter_map(|p| p.instructions_file(home).map(|f| (p.name, p.label, f))).collect()
}

/// `old` with our block replaced by `owner` (or removed when it's empty);
/// everything else in the file stays exactly as it was.
pub fn merged(old: &str, owner: &str) -> String {
    // (between two texts of yours, a blank line stays where the block was)
    let rest = block().replace_all(old, |c: &regex::Captures| {
        let m = c.get(0).expect("the whole match");
        if m.start() == 0 || m.end() == old.len() { "" } else { "\n\n" }
    }).trim_end_matches('\n').to_string();
    match (rest.is_empty(), owner.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("{rest}\n"),
        (true, false) => format!("{BEGIN}\n{owner}\n{END}\n"),
        (false, false) => format!("{rest}\n\n{BEGIN}\n{owner}\n{END}\n"),
    }
}

/// Put the prompt into each installed agent's instructions file (or take our
/// block out again when there's no prompt). One line per file changed.
pub fn sync(names: &[String]) -> Vec<String> {
    sync_files(&get(), instruction_files(&sys::home()), names)
}

fn sync_files(owner: &str, files: Vec<(String, String, PathBuf)>, names: &[String]) -> Vec<String> {
    use std::os::unix::fs::PermissionsExt;
    let mut done = Vec::new();
    for (name, label, f) in files {
        if !names.is_empty() && !names.contains(&name) {
            continue;
        }
        let old = match std::fs::read_to_string(&f) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(_) => { done.push(format!("{label}: couldn't read {}, left it alone", f.display())); continue; }
        };
        let new = merged(&old, owner);
        if new == old {
            continue;
        }
        // an instructions file that is a link into someone's dotfiles stays one
        let real = std::fs::canonicalize(&f).unwrap_or_else(|_| f.clone());
        let res = if new.is_empty() { std::fs::remove_file(&f) } else {
            let mode = std::fs::metadata(&real).map(|m| m.permissions().mode() & 0o777).unwrap_or(0o644);
            real.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| sys::write_file(&real, new.as_bytes(), mode))
        };
        done.push(match res {
            Ok(()) => format!("{label}: {} {}", if owner.is_empty() { "removed from" } else { "updated" }, f.display()),
            Err(e) => format!("{label}: couldn't write {} ({e})", f.display()),
        });
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleaned_capped_and_never_carrying_our_markers() {
        assert_eq!(clean("  a\r\nb\rc\u{1b}[31m\u{0}\t.  "), "a\nb\nc[31m\t.");
        assert_eq!(clean(&format!("x {BEGIN} y {END} z")), "x  y  z");
        assert_eq!(clean(&"щ".repeat(5000)).chars().count(), MAX_CHARS);
        assert_eq!(clean(" \n "), "");
    }

    #[test]
    fn comes_after_the_guards_rules_which_win() {
        let s = join("RULES", "be brief");
        assert!(s.starts_with("RULES\n\n") && s.ends_with("be brief") && s.contains("the rules above win"));
        assert_eq!(join("RULES", ""), "RULES");
        assert_eq!(join("", "x"), "Your owner's standing instructions:\nx");
    }

    #[test]
    fn our_block_in_an_agents_file_leaves_the_rest_alone() {
        let mine = "# My rules\n\n- tabs\n";
        let with = merged(mine, "be brief");
        assert!(with.starts_with("# My rules\n\n- tabs\n\n<!-- veloguard:") && with.ends_with(&format!("be brief\n{END}\n")));
        assert_eq!(merged(&with, "be loud"), merged(mine, "be loud"));
        assert_eq!(merged(&with, ""), mine);
        assert_eq!(merged(&merged("", "x"), ""), "");
        let between = format!("top\n\n{BEGIN}\nold\n{END}\nbottom\n");
        assert_eq!(merged(&between, ""), "top\n\nbottom\n");
    }

    #[test]
    fn sync_writes_removes_and_reports() {
        let d = sys::TempDir::new("vg-rs-owner-").unwrap();
        let (a, b) = (d.join(".a/CLAUDE.md"), d.join("b.md"));
        std::fs::write(&b, "mine\n").unwrap();
        let files = || vec![("a".to_string(), "A".to_string(), a.clone()), ("b".to_string(), "B".to_string(), b.clone())];
        assert_eq!(sync_files("hi", files(), &["b".into()]).len(), 1);
        assert!(!a.exists());
        assert_eq!(sync_files("hi", files(), &[]), [format!("A: updated {}", a.display())]);
        assert!(sync_files("hi", files(), &[]).is_empty());
        assert_eq!(sync_files("", files(), &[]).len(), 2);
        assert!(!a.exists()); // it held nothing but our block
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "mine\n");
    }
}
