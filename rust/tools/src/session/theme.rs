//! veloguard-theme — switch the VeloGuardOS desktop theme. A theme is a folder
//! under /usr/share/veloguard/themes/<name> holding hyprland.lua (Hyprland 0.55+;
//! hyprland.conf for older ones), waybar.css, mako.ini, alacritty.toml,
//! hyprlock.conf and gum.env.conf. The active theme is the symlink
//! ~/.config/veloguard/current -> that folder; the desktop configs source files
//! through that symlink, so switching is just a relink + reload.
//!
//!   veloguard-theme                 # same as: menu
//!   veloguard-theme ensure          # make sure a theme is selected
//!   veloguard-theme set <name>      # switch to a theme
//!   veloguard-theme menu            # pick a theme (wofi, rofi or zenity — veloguard-dmenu)
//!   veloguard-theme list            # list installed theme names
//!   veloguard-theme current         # print the active theme name
//!   veloguard-theme background      # print the active theme's wallpaper path
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use crate::{cmd, files, util};

struct Theme {
    themes: PathBuf,
    current: PathBuf,
    /// Colour files for the desktops whose configs can't read Waybar's CSS.
    generated: PathBuf,
    /// Albert's copy: it takes no links for its themes.
    launcher: PathBuf,
}

/// Where something could not be done: the script stopped there, saying this, with that code.
struct Stop(i32, String);
type Done = Result<(), Stop>;

/// `readlink -f`: every part but the last has to exist.
fn resolve(path: &Path) -> Option<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..40 {
        if let Ok(real) = path.canonicalize() { return Some(real); }
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        match std::fs::read_link(&path) {
            Ok(to) => path = parent.join(to),
            Err(_) => return Some(parent.canonicalize().ok()?.join(path.file_name()?)),
        }
    }
    None
}

fn failed(what: &Path, e: std::io::Error) -> Stop { Stop(1, format!("veloguard-theme: {}: {e}", what.display())) }

/// `ln -sfn`: the link replaces what is there; into it, when it is a real folder.
fn link(target: &Path, at: &Path) -> Done {
    let at = match std::fs::symlink_metadata(at) {
        Ok(m) if m.is_dir() => at.join(target.file_name().unwrap_or(OsStr::new("."))),
        _ => at.to_path_buf(),
    };
    let _ = std::fs::remove_file(&at);
    std::os::unix::fs::symlink(target, &at).map_err(|e| failed(&at, e))
}

fn make_parent(of: &Path) -> Done {
    let parent = of.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent).map_err(|e| failed(parent, e))
}

/// mako configs seeded from the old skel end with the theme include INSIDE the
/// [urgency=critical] section, where mako rejects it and exits — no
/// notifications at all. Move it to the global section. Only that exact shipped
/// layout (our comment + include as the last two lines) is touched.
fn moved_include(config: &[u8]) -> Option<Vec<u8>> {
    const COMMENT: &[u8] = b"# Theme colors (created/updated by `veloguard-theme`)";
    const INCLUDE: &[u8] = b"include=~/.config/veloguard/current/mako.ini";
    let mut lines: Vec<&[u8]> = config.strip_suffix(b"\n").unwrap_or(config).split(|c| *c == b'\n').collect();
    if lines.len() < 2 || lines.split_off(lines.len() - 2) != [COMMENT, INCLUDE] { return None; }
    let first = lines.iter().position(|l| !l.iter().all(u8::is_ascii_whitespace)).unwrap_or(lines.len());
    let (mut out, mut done) = (Vec::new(), false);
    for line in &lines[first..] {
        if !done && line.starts_with(b"[") {
            out.extend([INCLUDE, b"\n\n"].concat());
            done = true;
        }
        out.extend([line, &b"\n"[..]].concat());
    }
    if !done { out.extend([INCLUDE, b"\n"].concat()); }
    Some(out)
}

fn fix_mako_include() {
    let file = util::home().join(".config/mako/config");
    let Some(new) = file.is_file().then(|| std::fs::read(&file).ok()).flatten().and_then(|c| moved_include(&c)) else { return };
    let temp = util::home().join(".config/mako/config.vgtmp");
    if let Err(e) = std::fs::write(&temp, new).and_then(|()| std::fs::rename(&temp, &file)) { eprintln!("{}", failed(&file, e).1); }
}

/// awk's `print v / 255`: six significant digits.
fn share(v: u8) -> String {
    let x = f64::from(v) / 255.0;
    if v == 0 || v == 255 { return (v / 255).to_string(); }
    let text = format!("{x:.*}", (5 - x.log10().floor() as i32) as usize);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Theme {
    /// Theme names, sorted; folders and links to folders, no hidden ones.
    fn list(&self) -> Vec<String> {
        let entries = std::fs::read_dir(&self.themes).into_iter().flatten().flatten();
        let mut names: Vec<String> = entries.filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.')).collect();
        names.sort();
        names
    }

    /// The themes folder is there but holds none: listing it "fails".
    fn none_to_list(&self) -> bool { self.themes.is_dir() && self.list().is_empty() }

    fn background(&self) -> String {
        let dir = resolve(&self.current);
        let found = dir.and_then(|d| ["background", "background.png", "background.jpg"].iter().map(|f| d.join(f)).find(|f| std::fs::File::open(f).is_ok()));
        found.map_or_else(|| cmd::env_or("VELOGUARD_DEFAULT_BG", "/usr/share/backgrounds/veloguard/default.png"), |f| f.to_string_lossy().into_owned())
    }

    /// rofi, polybar, dunst, i3 and niri, from the theme's waybar.css palette:
    /// rewritten on every switch and session start.
    fn generate(&self) -> Done {
        let dir = resolve(&self.current).map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        let css = PathBuf::from(format!("{dir}/waybar.css"));
        if std::fs::File::open(&css).is_err() { return Ok(()); }
        std::fs::create_dir_all(&self.generated).map_err(|e| failed(&self.generated, e))?;
        cmd::run(&[OsStr::new("veloguard-theme-colors"), css.as_os_str(), self.generated.as_os_str()]);
        Ok(())
    }

    /// The theme's own albert.ini, else the generated one, where Albert looks. Was it another one?
    fn copy_launcher(&self) -> bool {
        let Some(new) = [&self.current, &self.generated].iter().find_map(|d| std::fs::read_to_string(d.join("albert.ini")).ok()) else { return false };
        if !self.launcher.is_symlink() && files::read(&self.launcher) == new { return false; }
        match util::write_atomic(&self.launcher, &new, 0o644) {
            Ok(()) => true,
            Err(e) => { eprintln!("{}", failed(&self.launcher, e).1); false }
        }
    }

    /// The Xfce panel's own colour (solid, from the theme).
    fn colour_panel(&self) {
        let colours = files::read(self.generated.join("polybar-colors.ini"));
        let hex = colours.lines().filter_map(|l| l.strip_prefix("background-solid = #")).find(|h| h.chars().count() == 6);
        let Some(hex) = hex else { return };
        let part = |i: usize| hex.get(i..i + 2).and_then(|h| u8::from_str_radix(h, 16).ok()).map(share);
        let (Some(r), Some(g), Some(b)) = (part(0), part(2), part(4)) else { return };
        cmd::ok(&["xfconf-query", "-c", "xfce4-panel", "-p", "/panels/panel-1/background-rgba", "-n", "-t", "double", "-s", &r,
                  "-t", "double", "-s", &g, "-t", "double", "-s", &b, "-t", "double", "-s", "0.92"]);
    }

    /// Best-effort live reload; harmless (and silent) outside a graphical session.
    fn reload(&self) -> Done {
        self.generate()?;
        match cmd::out(&["veloguard-session", "de"]).as_str() {
            "hyprland" => {
                cmd::ok(&["hyprctl", "reload"]);
                cmd::ok(&["makoctl", "reload"]);
            }
            "i3" => {
                cmd::ok(&["i3-msg", "reload"]);
                cmd::ok(&["polybar-msg", "cmd", "restart"]);
                cmd::ok(&["dunstctl", "reload"]);
            }
            "xfce" => self.colour_panel(),
            _ => {}
        }
        // (Albert reads its theme once; without one running this starts nothing)
        if self.copy_launcher() && cmd::ok(&["pgrep", "-x", "albert"]) { cmd::ok(&["albert", "restart"]); }
        cmd::ok(&["pkill", "-SIGUSR2", "-x", "waybar"]);
        cmd::ok(&["veloguard-session", "wallpaper"]);
        Ok(())
    }

    fn set(&self, name: &str) -> Done {
        let dir = self.themes.join(name);
        if !dir.is_dir() {
            return Err(Stop(1, format!("veloguard-theme: no such theme: {name}\navailable: {}", self.list().join(" "))));
        }
        make_parent(&self.current)?;
        link(&PathBuf::from(format!("{}/{name}", self.themes.display())), &self.current)?;
        self.reload()?;
        if cmd::have("notify-send") { cmd::run(&["notify-send", "VeloGuard", &format!("Theme: {name}")]); }
        Ok(())
    }

    /// Make sure the link points at a theme.
    fn ensure(&self) -> Done {
        fix_mako_include();
        if self.current.is_dir() { return Ok(()); }
        let default = cmd::env_or("VELOGUARD_DEFAULT_THEME", "aurora");
        let first = if self.themes.join(&default).is_dir() { Some(default) } else { self.list().into_iter().next() };
        let Some(first) = first else {
            return Err(Stop(1, format!("veloguard-theme: no themes installed in {}", self.themes.display())));
        };
        make_parent(&self.current)?;
        link(&PathBuf::from(format!("{}/{first}", self.themes.display())), &self.current)
    }

    fn menu(&self) -> Done {
        // an empty themes folder with nothing selected ends here without a word
        if !self.current.is_dir() && self.none_to_list() { fix_mako_include(); return Err(Stop(1, String::new())); }
        self.ensure()?;
        let rows: String = self.list().iter().map(|n| format!("{n}\n")).collect();
        let (rc, pick) = cmd::feed(&["veloguard-dmenu", "--width", "320", "--height", "260", "-p", "Theme"], rows.as_bytes());
        if rc != 0 || self.none_to_list() { return Ok(()); }
        if pick.is_empty() { return Err(Stop(1, String::new())); }
        self.set(&pick)
    }

    fn run(&self, args: &[String]) -> Done {
        let usage = |text: &str| Err(Stop(2, format!("usage: veloguard-theme {text}")));
        match args.first().map(String::as_str).filter(|a| !a.is_empty()).unwrap_or("menu") {
            "ensure" => {
                self.ensure()?;
                self.generate()?;
                self.copy_launcher();
                Ok(())
            }
            "set" => match args.get(1).filter(|n| !n.is_empty()) { Some(name) => self.set(name), None => usage("set <name>") },
            "menu" => self.menu(),
            "list" => {
                if self.none_to_list() { return Err(Stop(1, String::new())); }
                self.list().iter().for_each(|n| println!("{n}"));
                Ok(())
            }
            "current" => {
                if self.current.is_symlink() {
                    let real = resolve(&self.current);
                    println!("{}", real.as_deref().and_then(Path::file_name).map_or(String::new(), |n| n.to_string_lossy().into_owned()));
                }
                Ok(())
            }
            "background" => {
                let _ = self.ensure();
                println!("{}", self.background());
                Ok(())
            }
            _ => usage("{ensure|set <name>|menu|list|current|background}"),
        }
    }
}

pub fn main(args: &[String]) -> i32 {
    let path = |var: &str, otherwise: PathBuf| cmd::env(var).map_or(otherwise, PathBuf::from);
    let mine = util::home().join(".config/veloguard");
    let theme = Theme {
        themes: path("VELOGUARD_THEMES_DIR", "/usr/share/veloguard/themes".into()),
        current: path("VELOGUARD_CURRENT", mine.join("current")),
        generated: path("VELOGUARD_GENERATED", mine.join("generated")),
        launcher: path("XDG_DATA_HOME", util::home().join(".local/share")).join("albert/widgetsboxmodel/themes/VeloGuard.ini"),
    };
    let Err(Stop(code, said)) = theme.run(args) else { return 0 };
    if !said.is_empty() { eprintln!("{said}"); }
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_include_moves_above_the_first_section() {
        let old = b"\n\nfont=x\n[urgency=critical]\nb=1\n# Theme colors (created/updated by `veloguard-theme`)\ninclude=~/.config/veloguard/current/mako.ini\n";
        let new = b"font=x\ninclude=~/.config/veloguard/current/mako.ini\n\n[urgency=critical]\nb=1\n";
        assert_eq!(moved_include(old).unwrap(), new);
        assert_eq!(moved_include(new), None);
    }

    #[test]
    fn colours_as_awk_printed_them() {
        assert_eq!([0, 1, 16, 51, 128, 255].map(share), ["0", "0.00392157", "0.0627451", "0.2", "0.501961", "1"]);
    }
}
