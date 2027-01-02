//! VeloGuardOS's small system tools: one function each, grouped by whose they
//! are. veloguard-tools (main.rs) holds them all under many names; the few in
//! src/bin/ stand alone (ALONE says why).
//! (c) VeloGuardOS — IVELINYTBG1
pub mod bar;
pub mod clean_config;
pub mod cmd;
pub mod dbus;
pub mod desktop;
pub mod files;
pub mod glob;
pub mod guard;
pub mod hypr_migrate;
pub mod kimi;
pub mod netid;
pub mod provision;
pub mod session;
pub mod system;
pub mod theme_colors;
pub mod usage;
pub mod util;
pub mod voice;
pub mod x11;

/// A tool: /opt/veloguard/bin/NAME, and every other path that leads to it
/// (whose last part may be another name: `speedtest`).
pub struct Tool {
    pub name: &'static str,
    pub links: &'static [&'static str],
    pub what: &'static str,
    pub run: fn(&[String]) -> i32,
}

/// A program of its own (src/bin/NAME.rs), not a name of veloguard-tools:
/// polkit lets these act as root without a password, and it tells programs
/// apart by what a link leads to. A rule for the shared program would open
/// every tool, under any name a user links to it.
pub struct Alone {
    pub name: &'static str,
    pub links: &'static [&'static str],
}

const OWN: &[Tool] = &[
    Tool { name: "veloguard-ai-usage", links: &["/usr/local/bin/veloguard-ai-usage"], what: "how much every AI agent used today, and each plan's limits", run: usage::main },
    Tool { name: "veloguard-bar", links: &["/usr/local/bin/veloguard-bar"], what: "the bar's buttons for polybar and the Xfce panel", run: bar::main },
    Tool { name: "veloguard-clean-config-buttons", links: &["/usr/local/bin/veloguard-clean-config-buttons"], what: "VeloGuard's buttons in Clean Config's quick panel", run: clean_config::main },
    Tool { name: "veloguard-hypr-migrate", links: &["/usr/local/bin/veloguard-hypr-migrate"], what: "Hyprland accounts from hyprland.conf to Lua", run: hypr_migrate::main },
    Tool { name: "veloguard-kimi-usage", links: &["/usr/local/bin/veloguard-kimi-usage"], what: "Kimi Code's plan usage, from its own local server", run: kimi::main },
    Tool { name: "veloguard-netid", links: &["/usr/local/bin/veloguard-netid"], what: "which network this machine is on, as the guard sees it", run: netid::main },
    Tool { name: "veloguard-theme-colors", links: &["/usr/local/bin/veloguard-theme-colors"], what: "a theme's palette for rofi, polybar, dunst, i3, niri and Albert", run: theme_colors::main },
    Tool { name: "veloguard-voice", links: &["/usr/local/bin/veloguard-voice"], what: "Hey Guard: its pop-up, Voice ID, on and off", run: voice::main },
];

pub fn tools() -> impl Iterator<Item = &'static Tool> { [OWN, guard::TOOLS, desktop::TOOLS, session::TOOLS, system::TOOLS, provision::TOOLS].into_iter().flatten() }

pub fn alone() -> impl Iterator<Item = &'static Alone> { [guard::ALONE, session::ALONE].into_iter().flatten() }

/// The last part of a path.
pub fn base(path: &str) -> &str { path.rsplit('/').next().unwrap_or("") }

/// A tool by its name (`veloguard-` may be left out) or by the name of a link to it.
pub fn find(name: &str) -> Option<&'static Tool> {
    tools().find(|t| t.name == name || t.name.strip_prefix("veloguard-") == Some(name) || t.links.iter().any(|l| base(l) == name))
}

/// Our arguments, after putting SIGPIPE's default back: a reader that goes
/// away (`… | head -1`) ends us quietly, as it does any tool.
pub fn arguments() -> Vec<String> {
    // SAFETY: restoring a default disposition before any thread exists
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect()
}

/// `main` of a program that stands alone.
pub fn only(tool: fn(&[String]) -> i32) -> std::process::ExitCode {
    std::process::ExitCode::from(tool(arguments().get(1..).unwrap_or_default()) as u8)
}

/// Every name and the links to it, a line each: what iso/install-tree.sh lays out.
pub fn links() -> String {
    let all = tools().map(|t| (t.name, t.links)).chain(alone().map(|a| (a.name, a.links)));
    all.map(|(name, links)| [&[name], links].concat().join(" ") + "\n").collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_name_leads_to_one_tool() {
        let mut seen = std::collections::BTreeMap::new();
        for (name, links) in tools().map(|t| (t.name, t.links)).chain(alone().map(|a| (a.name, a.links))) {
            for n in links.iter().map(|l| base(l)).chain([name]) {
                assert_eq!(*seen.entry(n).or_insert(name), name, "{n}");
            }
            for l in links { assert!(l.starts_with('/') && !l.contains(' ') && !l.starts_with("/opt/veloguard/bin/"), "{l}"); }
        }
        for t in tools() { assert_eq!(find(t.name).map(|f| f.name), Some(t.name)); }
        for a in alone() { assert!(find(a.name).is_none(), "{} is a program of its own", a.name); }
        assert_eq!(find("netid").unwrap().name, "veloguard-netid");
    }
}
