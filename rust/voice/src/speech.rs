//! Saying it: Piper by default; VELOGUARD_TTS=indextts2, or =cmd for any local
//! speech program (VELOGUARD_TTS_CMD). Whatever makes the sound sits in a
//! `Player`, so ✕ stops the voice mid-sentence.

use crate::sherpa::Tts;
use crate::sound;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use veloguard::{shlex, sys};

/// A speech program that never finishes doesn't hold up the assistant.
const LIMIT: Duration = Duration::from_secs(120);

/// The program making the sound, while it does.
#[derive(Default)]
pub struct Player(Mutex<Option<Child>>);

impl Player {
    fn slot(&self) -> std::sync::MutexGuard<'_, Option<Child>> { self.0.lock().unwrap_or_else(|e| e.into_inner()) }

    /// Until it ends, is stopped, or the time is up: did it end well?
    pub fn play(&self, c: Child, limit: Duration, wanted: &dyn Fn() -> bool) -> bool {
        *self.slot() = Some(c);
        let t = Instant::now();
        loop {
            let mut s = self.slot();
            let Some(c) = s.as_mut() else { return false };
            match c.try_wait() {
                Ok(None) if t.elapsed() < limit && wanted() => {}
                Ok(Some(st)) => { *s = None; return st.success(); }
                _ => { let _ = c.kill(); let _ = c.wait(); *s = None; return false; }
            }
            drop(s);
            std::thread::sleep(Duration::from_millis(30));
        }
    }

    pub fn stop(&self) {
        // SAFETY: a child in the slot hasn't been waited for: the id is still its own
        if let Some(c) = self.slot().as_ref() { unsafe { libc::kill(c.id() as i32, libc::SIGTERM) }; }
    }
}

/// (argv, what goes on stdin) for one answer. Split the way a shell would split
/// it, but no shell ever runs it: {text} and {wav} fill in whole arguments (or
/// parts of one, `--text={text}`) in a single pass, so nothing in an answer can
/// become a command or another placeholder. Without {text}, it goes on stdin.
pub fn command(template: &str, text: &str, wav: &str) -> Result<(Vec<String>, Option<String>), String> {
    let argv = shlex::split(template)?;
    if argv.is_empty() { return Err("VELOGUARD_TTS_CMD is empty".into()); }
    let fill = |a: &String| {
        let (mut out, mut rest) = (String::new(), a.as_str());
        while let Some(i) = rest.find('{') {
            out.push_str(&rest[..i]);
            rest = &rest[i..];
            let (with, n) = if rest.starts_with("{text}") { (text, 6) } else if rest.starts_with("{wav}") { (wav, 5) } else { ("{", 1) };
            out.push_str(with);
            rest = &rest[n..];
        }
        out + rest
    };
    Ok((argv.iter().map(fill).collect(), (!template.contains("{text}")).then(|| text.to_string())))
}

fn start(argv: &[String], stdin: Option<String>) -> Option<Child> {
    let mut c = sys::command(argv).stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::null()).spawn().ok()?;
    if let (Some(mut pipe), Some(text)) = (c.stdin.take(), stdin) { std::thread::spawn(move || std::io::Write::write_all(&mut pipe, text.as_bytes())); }
    Some(c)
}

fn play(p: &Player, wav: &Path, wanted: &dyn Fn() -> bool) {
    let Some(player) = ["paplay", "aplay"].iter().find_map(|n| sys::which(n)) else { return };
    if wav.exists() && wanted() && let Some(c) = start(&[player, wav.to_string_lossy().into_owned()], None) { p.play(c, LIMIT, wanted); }
}

/// Any local speech program. With {wav} in the template it writes the sound and
/// the player here plays it; without, it speaks by itself. Misconfigured (empty,
/// won't split, not installed): silent, like a missing Piper voice.
fn by_command(p: &Player, template: &str, text: &str, wanted: &dyn Fn() -> bool) {
    let Ok(d) = sys::TempDir::new("vg-say-") else { return };
    let wav = d.join("answer.wav");
    let Ok((argv, stdin)) = command(template, text, &wav.to_string_lossy()) else { return };
    let Some(c) = start(&argv, stdin) else { return };
    if p.play(c, LIMIT, wanted) && template.contains("{wav}") { play(p, &wav, wanted); }
}

fn voice(models: &Path) -> PathBuf {
    std::env::var("VELOGUARD_PIPER_VOICE").ok().filter(|v| !v.is_empty()).map_or_else(|| models.join("piper/voice.onnx"), PathBuf::from)
}

/// Out loud, to the end — or as long as it's `wanted`.
pub fn speak(p: &Player, models: &Path, text: &str, wanted: &dyn Fn() -> bool) {
    match std::env::var("VELOGUARD_TTS").as_deref().unwrap_or("piper") {
        "cmd" => by_command(p, &std::env::var("VELOGUARD_TTS_CMD").unwrap_or_default(), text, wanted),
        "indextts2" => by_command(p, "indextts2 --text {text}", text, wanted),
        _ => {
            let v = voice(models);
            if !v.exists() || !["paplay", "aplay"].iter().any(|n| sys::which(n).is_some()) { return; }
            let said = Tts::new(models, &v, false).and_then(|t| t.say(text, 1.0));
            let Ok(d) = sys::TempDir::new("vg-say-") else { return };
            match said.and_then(|(a, rate)| sound::write_wav(&d.join("answer.wav"), &a, rate).map_err(|e| e.to_string())) {
                Ok(()) => play(p, &d.join("answer.wav"), wanted),
                Err(e) => eprintln!("voice: {e}"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_never_becomes_a_command() {
        let evil = "x; rm -rf ~ $(id) {wav} \"quoted\"";
        let (argv, stdin) = command("tts --text={text} -o {wav} 'a b' {other}", evil, "/tmp/a.wav").unwrap();
        assert_eq!((argv, stdin), (vec!["tts".into(), format!("--text={evil}"), "-o".into(), "/tmp/a.wav".into(), "a b".into(), "{other}".into()], None));
        assert_eq!(command("cat", evil, "").unwrap(), (vec!["cat".to_string()], Some(evil.to_string())));
        assert!(command("", "x", "").is_err() && command("say 'x", "x", "").is_err());
    }

    #[test]
    fn a_speech_program_gets_the_text_and_stops_when_told() {
        let d = sys::TempDir::new("vg-tts-").unwrap();
        let (out, p) = (d.join("said"), Player::default());
        by_command(&p, &format!("tee {}", out.display()), "read me", &|| true);
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "read me");
        for silent in ["", "no-such-speech-program {text}", "unbalanced \"quote {text}"] { by_command(&p, silent, "x", &|| true); }
        std::thread::scope(|s| {
            let t = Instant::now();
            s.spawn(|| by_command(&p, "sleep 30", "x", &|| true));
            while p.slot().is_none() { std::thread::sleep(Duration::from_millis(5)); }
            p.stop();
            while p.slot().is_some() { std::thread::sleep(Duration::from_millis(5)); }
            assert!(t.elapsed() < Duration::from_secs(5));
        });
        let t = Instant::now();
        by_command(&p, "sleep 30", "x", &|| false); // ✕ before it began
        assert!(t.elapsed() < Duration::from_secs(5));
    }

    /// speak() reads which program from the environment and finds the player on
    /// PATH: a process of its own, with stand-ins for both.
    #[test]
    fn a_program_that_writes_a_wav_is_played() {
        if std::env::var_os("VG_SPEAK").is_some() {
            return speak(&Player::default(), Path::new("/nonexistent"), "hello there", &|| true);
        }
        let d = sys::TempDir::new("vg-tts-wav-").unwrap();
        let log = d.join("calls");
        for (name, does) in [("file-tts", "echo RIFF > \"$2\""), ("paplay", "")] {
            let body = format!("#!/bin/sh\necho \"{name} $*\" >> {}\n{does}\n", log.display());
            sys::write_file(&d.join(name), body.as_bytes(), 0o755).unwrap();
        }
        let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "speech::tests::a_program_that_writes_a_wav_is_played"])
            .env("PATH", format!("{}:/usr/bin:/bin", d.0.display())).env("VELOGUARD_TTS", "cmd")
            .env("VELOGUARD_TTS_CMD", "file-tts --out {wav} {text}").env("VG_SPEAK", "1").output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        let calls = std::fs::read_to_string(log).unwrap();
        let wav = calls.split_whitespace().nth(2).unwrap();
        assert_eq!(calls, format!("file-tts --out {wav} hello there\npaplay {wav}\n"));
        assert!(wav.ends_with(".wav"));
    }
}
