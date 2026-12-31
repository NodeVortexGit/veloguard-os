//! veloguard-bulgarian-mode on|off|toggle|status|selftest — 🇧🇬 an easter egg,
//! UI only.
//!
//! ON  : the wallpaper becomes a random slideshow of Bulgarian_Mode/wallpapers,
//!       and Bulgarian_Mode/Music plays on shuffle — both loop until you turn it
//!       off. OFF: music stops, slideshow stops, your wallpaper is restored.
//!
//! VELOGUARD_BG_DIR: the assets; VELOGUARD_BGMODE_SECONDS: how long a picture
//! stays; VELOGUARD_BGMODE_DRYRUN: say instead of doing.
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use crate::{base, cmd, files, util};

const ME: &str = "veloguard-bulgarian-mode";
const BACKGROUND: &str = "org.gnome.desktop.background";
const PICTURES: &[&str] = &["jpg", "jpeg", "png", "webp", "gif"];
const SONGS: &[&str] = &["mp3", "flac", "ogg", "wav", "m4a", "opus"];

struct Mode { dry: bool, assets: String, state: String }

fn say(line: &str) { println!("🇧🇬 {line}"); }

/// In a random order.
fn shuffled<T>(mut items: Vec<T>) -> Vec<T> {
    let mut random = vec![0u8; items.len() * 8];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut random)).is_ok() {
        for (i, r) in (1..items.len()).rev().zip(random.chunks_exact(8)) {
            items.swap(i, (u64::from_ne_bytes(r.try_into().unwrap()) % (i as u64 + 1)) as usize);
        }
    }
    items
}

/// Every file of these kinds in the folder and below (links aren't followed).
fn find(dir: &Path, kinds: &[&str], out: &mut Vec<PathBuf>) {
    if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) { return; }
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        match e.file_type() {
            Ok(t) if t.is_dir() => find(&path, kinds, out),
            Ok(t) if t.is_file() => {
                if path.to_string_lossy().rsplit_once('.').is_some_and(|(_, x)| kinds.iter().any(|k| x.eq_ignore_ascii_case(k))) { out.push(path) }
            }
            _ => {}
        }
    }
}

fn set_wallpaper(image: &str) {
    if cmd::have("swaybg") {
        cmd::run(&["pkill", "-x", "swaybg"]);
        cmd::detached(&["swaybg", "-i", image, "-m", "fill"]);
    } else if cmd::have("gsettings") {
        let uri = format!("file://{image}");
        for (key, value) in [("picture-uri", uri.as_str()), ("picture-uri-dark", &uri), ("picture-options", "zoom")] {
            cmd::run(&["gsettings", "set", BACKGROUND, key, value]);
        }
    }
}

/// `sleep`'s way of saying how long: 20, 0.5, 2m…
fn seconds(text: &str) -> Option<f64> {
    let (number, unit) = [('s', 1.0), ('m', 60.0), ('h', 3600.0), ('d', 86400.0)].iter().find_map(|(c, u)| Some((text.strip_suffix(*c)?, *u))).unwrap_or((text, 1.0));
    number.parse::<f64>().ok().map(|n| n * unit).filter(|s| *s >= 0.0 && s.is_finite())
}

impl Mode {
    fn find_assets() -> String {
        // the repo's folder, next to the tree this program is in
        let tree = std::env::current_exe().ok().and_then(|p| p.parent()?.parent()?.parent().map(|t| t.join("Bulgarian_Mode")));
        let given = cmd::env("VELOGUARD_BG_DIR");
        let places = [given, Some("/usr/share/veloguard/Bulgarian_Mode".into()), Some("/opt/Bulgarian_Mode".into()), tree.map(|t| t.to_string_lossy().into_owned())];
        places.into_iter().flatten().find(|d| Path::new(d).is_dir()).unwrap_or_default()
    }

    fn pictures(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        find(Path::new(&format!("{}/wallpapers", self.assets)), PICTURES, &mut out);
        out
    }

    fn songs(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        find(Path::new(&format!("{}/Music", self.assets)), SONGS, &mut out);
        out
    }

    fn file(&self, name: &str) -> String { format!("{}/{name}", self.state) }

    fn saved(&self) -> String { self.file("wallpaper.saved") }

    fn running(&self) -> bool {
        let pid = files::read(self.file("wall.pid")).trim().parse::<i32>().ok().filter(|p| *p > 0);
        // SAFETY: signal 0 only asks
        pid.is_some_and(|p| unsafe { libc::kill(p, 0) == 0 })
    }

    fn wall_loop(&self) -> i32 {
        let given = cmd::env_or("VELOGUARD_BGMODE_SECONDS", "20");
        let interval = seconds(&given).unwrap_or(20.0);
        loop {
            // the pictures shown before are our children until we take note that they're gone
            // SAFETY: only asks about children that have already ended
            while unsafe { libc::waitpid(-1, std::ptr::null_mut(), libc::WNOHANG) } > 0 {}
            if let Some(image) = shuffled(self.pictures()).first() {
                let image = image.to_string_lossy();
                if self.dry { println!("[dry] wallpaper → {}", base(&image)) } else { set_wallpaper(&image) }
            }
            cmd::sleep(interval);
        }
    }

    fn music_loop(&self) -> i32 {
        if !self.dry && cmd::have("mpv") {
            let music = format!("{}/Music", self.assets);
            let mut all: Vec<String> = super::wifi_autodetect::names(&music).into_iter().map(|n| format!("{music}/{n}")).collect();
            if all.is_empty() { all.push(format!("{music}/*")); }
            let argv: Vec<String> = ["mpv", "--no-video", "--shuffle", "--loop-playlist", "--really-quiet"].map(str::to_string).into_iter().chain(all).collect();
            return cmd::exec(&argv);
        }
        loop { // reshuffle every pass
            let mut player = true;
            for song in shuffled(self.songs()) {
                let song = song.to_string_lossy();
                if self.dry {
                    println!("[dry] play → {}", base(&song));
                    cmd::sleep(0.2);
                } else {
                    player = cmd::have("ffplay");
                    cmd::ok(&["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet", &song]);
                }
            }
            if !player || self.songs().is_empty() { cmd::sleep(2.0); } // nothing to play (or with): idle
        }
    }

    /// Start one of the two loops on its own; its number goes into the file.
    fn spawn(&self, loop_name: &str, pid_file: &str) {
        let mut c = std::process::Command::new(super::called_as(ME));
        c.arg(loop_name);
        util::own_session(&mut c).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match c.spawn() {
            Ok(child) => {
                let file = self.file(pid_file);
                if let Err(e) = std::fs::write(&file, format!("{}\n", child.id())) { eprintln!("{ME}: {file}: {e}"); }
            }
            Err(e) => eprintln!("{ME}: {e}"),
        }
    }

    fn start(&self) -> i32 {
        if self.assets.is_empty() {
            println!("Bulgarian_Mode assets not found (set VELOGUARD_BG_DIR)");
            return 1;
        }
        if self.running() {
            say("already ON");
            return 0;
        }
        let _ = std::fs::create_dir_all(&self.state);
        // Save ALL three keys the slideshow touches: it sets picture-uri-dark too,
        // and restoring only picture-uri left the *dark* wallpaper on a Bulgarian image.
        let mut saved = String::new();
        if self.dry {
            saved = "picture-uri\t'file:///DRY-original.png'\n".into();
        } else if cmd::have("gsettings") && !cmd::have("swaybg") {
            // GNOME only: with swaybg the theme's background is read again instead
            for key in ["picture-uri", "picture-uri-dark", "picture-options"] {
                saved += &format!("{key}\t{}\n", cmd::out(&["gsettings", "get", BACKGROUND, key]));
            }
        }
        if let Err(e) = std::fs::write(self.saved(), saved) { eprintln!("{ME}: {}: {e}", self.saved()); }
        self.spawn("__wall", "wall.pid");
        self.spawn("__music", "music.pid");
        say("Bulgarian Mode ON — folk slideshow + shuffled music. Честито! 🎉");
        cmd::ok(&["notify-send", "🇧🇬 Bulgarian Mode ON", "Folk slideshow + shuffled music"]);
        0
    }

    fn restore_wallpaper(&self) {
        if cmd::have("swaybg") {
            cmd::run(&["pkill", "-x", "swaybg"]);
            let (rc, mut background) = cmd::get(&["veloguard-theme", "background"]);
            if rc != 0 { background = format!("{background}\n/usr/share/backgrounds/veloguard/default.png").trim_start_matches('\n').to_string(); }
            cmd::detached(&["swaybg", "-i", &background, "-m", "fill"]);
        } else if Path::new(&self.saved()).is_file() && cmd::have("gsettings") {
            for line in files::read(self.saved()).split_terminator('\n') {
                let Some((key, value)) = line.trim_matches('\t').split_once('\t') else { continue };
                cmd::out(&["gsettings", "set", BACKGROUND, key, value.trim_start_matches('\t')]);
            }
        }
    }

    fn stop(&self) -> i32 {
        for name in ["wall.pid", "music.pid"] {
            let file = self.file(name);
            if !Path::new(&file).is_file() { continue; }
            if let Some(pid) = files::read(&file).trim().parse::<i32>().ok().filter(|p| *p > 0) {
                // SAFETY: signals to the group we started, else to the process
                unsafe {
                    if libc::kill(-pid, libc::SIGTERM) != 0 { libc::kill(pid, libc::SIGTERM); }
                }
            }
            let _ = std::fs::remove_file(file);
        }
        cmd::run(&["pkill", "-f", &format!("{} __music", super::called_as(ME))]);
        if self.dry {
            println!("[dry] restore wallpaper");
            if let Ok(saved) = std::fs::read(self.saved()) {
                for line in String::from_utf8_lossy(&saved).split_inclusive('\n') { print!("[dry]   {line}"); }
                let _ = std::io::stdout().flush();
            }
        } else {
            self.restore_wallpaper();
        }
        let _ = std::fs::remove_file(self.saved());
        say("Bulgarian Mode OFF — wallpaper restored.");
        cmd::ok(&["notify-send", "Bulgarian Mode OFF"]);
        0
    }

    fn selftest(&self) -> i32 {
        let (pictures, songs) = (self.pictures(), self.songs());
        println!("assets : {}", if self.assets.is_empty() { "NOT FOUND" } else { &self.assets });
        println!("images : {}    songs: {}", pictures.len(), songs.len());
        let pick = shuffled(pictures).first().map(|p| base(&p.to_string_lossy()).to_string()).unwrap_or_default();
        println!("random wallpaper pick: {pick}");
        println!("shuffled playlist:");
        for song in shuffled(songs) { println!("  • {}", base(&song.to_string_lossy())); }
        // as before: it fails when there is no music folder to look through
        i32::from(!Path::new(&format!("{}/Music", self.assets)).exists())
    }
}

pub fn main(args: &[String]) -> i32 {
    let mode = Mode {
        dry: cmd::env("VELOGUARD_BGMODE_DRYRUN").is_some(),
        assets: Mode::find_assets(),
        state: format!("{}/veloguard-bgmode", cmd::env_or("XDG_RUNTIME_DIR", "/tmp")),
    };
    match args.first().map(String::as_str).filter(|a| !a.is_empty()).unwrap_or("toggle") {
        "on" | "start" => mode.start(),
        "off" | "stop" => mode.stop(),
        "toggle" => if mode.running() { mode.stop() } else { mode.start() },
        "status" => {
            say(if mode.running() { "ON" } else { "OFF" });
            0
        }
        "selftest" => mode.selftest(),
        "__wall" => mode.wall_loop(),
        "__music" => mode.music_loop(),
        _ => {
            println!("usage: veloguard-bulgarian-mode on|off|toggle|status|selftest");
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_intervals_and_the_shuffle() {
        assert_eq!([seconds("20"), seconds("0.5"), seconds("2m"), seconds("soon"), seconds("-1")], [Some(20.0), Some(0.5), Some(120.0), None, None]);
        let mut got = shuffled((0..50).collect());
        got.sort();
        assert_eq!(got, (0..50).collect::<Vec<_>>());
        let d = files::Temp::folder("vg-bg-").unwrap();
        for f in ["a.JPG", "b.txt", "deep/c.webp", "png"] {
            std::fs::create_dir_all(d.path().join(f).parent().unwrap()).unwrap();
            std::fs::write(d.path().join(f), "").unwrap();
        }
        let mut found = Vec::new();
        find(d.path(), PICTURES, &mut found);
        found.sort();
        assert_eq!(found, [d.path().join("a.JPG"), d.path().join("deep/c.webp")]);
    }
}
