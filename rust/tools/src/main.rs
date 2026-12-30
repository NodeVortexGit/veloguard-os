//! veloguard-tools — VeloGuardOS's small system tools, one program under many
//! names: each tool is a link to it (veloguard-bar → veloguard-tools), as with
//! busybox, so an update brings one file. `veloguard-tools NAME …` works too.
//!
//! Static (musl): it runs whatever library versions the machine has, on x86_64
//! and aarch64 alike. What each tool does is at the top of its own file.
//! (c) VeloGuardOS — IVELINYTBG1
mod bar;
mod clean_config;
mod glob;
mod hypr_migrate;
mod kimi;
mod netid;
mod theme_colors;
mod usage;
mod util;
mod voice;
mod x11;

type Tool = fn(&[String]) -> i32;

const TOOLS: &[(&str, &str, Tool)] = &[
    ("veloguard-ai-usage", "how much every AI agent used today, and each plan's limits", usage::main),
    ("veloguard-bar", "the bar's buttons for polybar and the Xfce panel", bar::main),
    ("veloguard-clean-config-buttons", "VeloGuard's buttons in Clean Config's quick panel", clean_config::main),
    ("veloguard-hypr-migrate", "Hyprland accounts from hyprland.conf to Lua", hypr_migrate::main),
    ("veloguard-kimi-usage", "Kimi Code's plan usage, from its own local server", kimi::main),
    ("veloguard-netid", "which network this machine is on, as the guard sees it", netid::main),
    ("veloguard-theme-colors", "a theme's palette for rofi, polybar, dunst, i3 and niri", theme_colors::main),
    ("veloguard-voice", "Hey Guard: its pop-up, Voice ID, on and off", voice::main),
];

fn main() -> std::process::ExitCode {
    // a reader that goes away (`… | head -1`) ends us quietly, as for any tool
    // SAFETY: restoring a default disposition before any thread exists
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
    let mut args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    let base = |s: &str| s.rsplit('/').next().unwrap_or("").to_string();
    let mut name = args.first().map(|a| base(a)).unwrap_or_default();
    let find = |n: &str| TOOLS.iter().find(|t| t.0 == n || t.0.strip_prefix("veloguard-") == Some(n));
    if !args.is_empty() {
        args.remove(0);
    }
    if find(&name).is_none() && !args.is_empty() {
        name = args.remove(0);
    }
    match find(&name) {
        Some((_, _, tool)) => std::process::ExitCode::from(tool(&args) as u8),
        None => {
            eprintln!("veloguard-tools NAME [ARGS…]");
            for (n, what, _) in TOOLS {
                eprintln!("  {n:<31} {what}");
            }
            std::process::ExitCode::from(2)
        }
    }
}
