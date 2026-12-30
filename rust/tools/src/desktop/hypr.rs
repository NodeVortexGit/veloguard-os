//! veloguard-hypr — the few Hyprland dispatches VeloGuardOS scripts send, in a
//! form every Hyprland accepts. Since 0.57 `hyprctl dispatch` evaluates Lua
//! (`hyprctl dispatch 'hl.dsp.exit()'`); the old `hyprctl dispatch exit` /
//! `dpms off` is a Lua syntax error there, so the power menu's "Log out" and
//! hypridle's screen-off silently did nothing. Lua first, then the legacy form
//! for releases before the Lua config.
//!
//!   veloguard-hypr dpms on|off|toggle
//!   veloguard-hypr exit
use crate::cmd;

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    let (what, how) = (arg(0), arg(1));
    // niri runs the same hypridle setup: an older hypridle.conf still says
    // `veloguard-hypr dpms …` there, so hand those to niri's own command.
    if cmd::env("HYPRLAND_INSTANCE_SIGNATURE").is_none() && cmd::env("NIRI_SOCKET").is_some() && what == "dpms" {
        return cmd::exec(&["veloguard-session", "dpms", how]);
    }
    let (lua, legacy) = match what {
        "dpms" if ["on", "off", "toggle"].contains(&how) => (format!("hl.dsp.dpms({{ action = \"{how}\" }})"), vec!["dpms", how]),
        "dpms" => return usage("usage: veloguard-hypr dpms on|off|toggle"),
        "exit" => ("hl.dsp.exit()".to_string(), vec!["exit"]),
        _ => return usage("usage: veloguard-hypr dpms on|off|toggle | exit"),
    };
    if dispatch(&lua) { return 0; }
    cmd::run(&[vec!["hyprctl", "dispatch"], legacy].concat())
}

/// `hyprctl dispatch LUA`: did this Hyprland take it?
pub fn dispatch(lua: &str) -> bool { cmd::both(&["hyprctl", "dispatch", lua]).1.split('\n').next() == Some("ok") }

fn usage(line: &str) -> i32 {
    eprintln!("{line}");
    2
}
