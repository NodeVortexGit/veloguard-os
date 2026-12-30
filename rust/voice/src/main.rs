//! veloguard-voiced — "Hey Guard" → Voice ID → listen → the brain answers → the
//! pop-up. What `veloguard voice` runs (veloguard-voice.service, per person).
//! Everything runs here, on the CPU; nothing leaves the machine but the question
//! itself, to whichever brain is chosen.
//!
//!   wake      a keyword spotter (streaming zipformer, 3.3 M params, int8, one
//!             thread), open vocabulary: the wake phrase is the person's to pick
//!             (`veloguard setup`), no training
//!   voice ID  a speaker embedding (CAM++, VoxCeleb). Enrolled (`veloguard-voice
//!             enroll`, Voice Match-style: say the phrase a few times), only that
//!             voice wakes it; anyone else's "hey guard" is ignored, silently
//!   listen    silero's voice activity detector ends the question; Whisper
//!             (base.en, int8) writes it down
//!   answer    the active brain, with the owner's standing instructions — shown
//!             in the pop-up, and spoken with Piper when the situation allows
//!
//! All of it is sherpa-onnx's C library with models install-voice.sh fetches
//! (sherpa.rs). While waiting only the detector and the spotter run.
//! (c) VeloGuardOS — IVELINYTBG1

mod assistant;
mod bus;
mod phrase;
mod sherpa;
mod sound;
mod speech;
mod voiceid;

use assistant::{Assistant, Ears, Mind};
use bus::{Bus, Out, Printed};
use phrase::Trouble;
use serde_json::{Value, json};
use sherpa::{Hearing, SR, Speaker, Spotter, Stream, Stt, Tts, Vad};
use sound::{Mic, resample, speech_part};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use veloguard::wizard::{DEFAULT_WAKE, title, voice_models, voice_socket};
use veloguard::{ai, memory, state, sys};
use voiceid::VoiceId;

const USAGE: &str = "usage: veloguard-voiced [daemon | status | test [--fast] WAV… | enroll-files WAV… | forget | check-phrase PHRASE | say TEXT WAV]";

/// The models that listen.
struct Models {
    spotter: Spotter,
    vad: Vad,
    speaker: Speaker,
    /// Two streams of the same sound, the second shifted half a model chunk
    /// (0.32 s): whether the phrase is caught depends on where it falls on the
    /// chunk grid, and the two grids catch each other's misses (85 % → 93 % of
    /// wake phrases in the tests, no extra false wakes). Fresh when speech starts
    /// — a phrase near the start of a stream is the spotter's best case.
    streams: Option<[Stream; 2]>,
}

fn kws(models: &Path) -> Result<PathBuf, String> {
    std::fs::read_dir(models.join("kws")).into_iter().flatten().flatten().map(|e| e.path())
        .find(|p| p.is_dir() && p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("sherpa-onnx-kws-")))
        .ok_or_else(|| format!("no wake phrase model in {}", models.display()))
}

fn silence(seconds: f64) -> Vec<f32> { vec![0.0; (seconds * SR as f64) as usize] }

fn threshold() -> f32 { std::env::var("VELOGUARD_WAKE_THRESHOLD").ok().and_then(|t| t.parse().ok()).unwrap_or(0.25) }

fn says(spotter: &Spotter, audio: &[f32]) -> bool {
    let s = spotter.stream();
    s.feed(audio);
    s.feed(&silence(0.66));
    s.end();
    spotter.heard(&s)
}

const CLIPS: usize = 12;

/// The spellings to listen for, and in how many of the CLIPS they're caught: the
/// machine says the phrase to itself with its own voice and, when the plain
/// spelling misses too often, adds how the spotter's model hears it. Remembered,
/// so it's done once a phrase. The built-in phrase needs none of it (None), nor
/// is anything counted when it can't be done: just the plain spelling then.
fn spellings(models: &Path, kws: &Path, phrase: &str, tokens: Vec<String>) -> (Vec<Vec<String>>, Option<usize>) {
    let plain = vec![tokens];
    if phrase == DEFAULT_WAKE { return (plain, None); }
    let kept: Value = serde_json::from_str(&memory::pref("wake_spellings", "")).unwrap_or_default();
    if kept["phrase"] == phrase
        && let (Ok(s), Some(n)) = (serde_json::from_value::<Vec<Vec<String>>>(kept["spellings"].clone()), kept["caught"].as_u64())
        && s.first() == plain.first() { // (else another model spells it another way now)
        return (s, Some(n as usize));
    }
    match learn(models, kws, phrase, &plain) {
        Ok((s, n)) => {
            if let Err(e) = memory::set_pref("wake_spellings", &json!({"phrase": phrase, "spellings": s, "caught": n}).to_string()) { eprintln!("voice: {e}"); }
            (s, Some(n))
        }
        Err(e) => { eprintln!("voice: couldn't try the wake phrase out: {e}"); (plain, None) }
    }
}

fn learn(models: &Path, kws: &Path, phrase: &str, plain: &[Vec<String>]) -> Result<(Vec<Vec<String>>, usize), String> {
    let voice = Tts::new(models, &models.join("piper/voice.onnx"), true)?;
    let mut clips = vec![];
    for end in [".", "!"] {
        for speed in [0.75, 0.85, 0.95, 1.05, 1.15, 1.3] {
            let (a, rate) = voice.say(&format!("{}{end}", title(phrase)), speed)?;
            clips.push(resample(&a, rate));
        }
    }
    let caught = |spellings: &[Vec<String>]| -> Result<usize, String> {
        let spotter = Spotter::new(models, kws, spellings, threshold())?;
        Ok(clips.iter().filter(|c| says(&spotter, c)).count())
    };
    let n = caught(plain)?;
    if n >= 9 { return Ok((plain.to_vec(), n)); }
    let hearing = Hearing::new(models, kws)?;
    let heard: Vec<_> = clips.iter().map(|c| hearing.pieces(c)).collect();
    let all = [plain, &phrase::alike(&plain[0], &heard)].concat();
    let n = caught(&all)?;
    Ok((all, n))
}

impl Models {
    /// Listening for the person's phrase — or, when the spotter can't spell it,
    /// for the built-in one (there's nothing else it could spot), with why. Each
    /// start tries the person's phrase again. → (models, the phrase, the problem)
    fn load(models: &Path) -> Result<(Models, String, Option<String>), String> {
        let kws = kws(models)?;
        let spell = |p: &str| phrase::tokens(p, &kws).map_err(|t| match t { Trouble::Phrase(e) => (true, e), Trouble::Other(e) => (false, e) });
        let wanted = memory::pref("wake_word", DEFAULT_WAKE);
        let (tokens, wake, problem) = match spell(&wanted) {
            Ok(t) => (t, wanted, None),
            Err((true, why)) => (spell(DEFAULT_WAKE).map_err(|e| e.1)?, DEFAULT_WAKE.to_string(), Some(why)),
            Err((false, e)) => return Err(e),
        };
        let (all, _) = spellings(models, &kws, &wake, tokens);
        let m = Models { spotter: Spotter::new(models, &kws, &all, threshold())?, vad: Vad::new(models)?, speaker: Speaker::new(models)?, streams: None };
        Ok((m, wake, problem))
    }
}

impl Ears for Models {
    fn speech(&mut self, chunk: &[f32]) -> bool { self.vad.speech(chunk) }

    fn quiet(&mut self) {
        self.vad.reset();
        self.streams = None;
    }

    fn begin(&mut self, before: &[f32]) -> bool {
        let s = [self.spotter.stream(), self.spotter.stream()];
        s[1].feed(&silence(0.32));
        self.streams = Some(s);
        self.hears_wake(before)
    }

    fn hears_wake(&mut self, chunk: &[f32]) -> bool {
        self.streams.iter().flatten().any(|s| { s.feed(chunk); self.spotter.heard(s) })
    }

    fn says_wake(&self, audio: &[f32]) -> bool { says(&self.spotter, audio) }

    fn voice(&self, audio: &[f32]) -> Vec<f32> { self.speaker.embedding(audio) }
}

/// This machine and its brain.
#[derive(Clone)]
struct Machine { models: PathBuf, stt: Arc<Mutex<Option<Stt>>> }

impl Machine {
    fn new(models: &Path) -> Machine { Machine { models: models.into(), stt: Arc::default() } }
}

fn answer(argv: &[&str], seconds: u64) -> Option<String> {
    sys::capture(&mut sys::command(argv), None, Some(Duration::from_secs(seconds))).ok().filter(sys::Done::ok).map(|d| d.text().trim().to_string())
}

impl Mind for Machine {
    /// Is this person's graphical session locked? (logind's LockedHint — set by
    /// the lock screens that report it; best effort.)
    fn locked(&self) -> bool {
        answer(&["loginctl", "show-user", &sys::uid().to_string(), "-p", "Display", "--value"], 2).filter(|s| !s.is_empty())
            .and_then(|s| answer(&["loginctl", "show-session", &s, "-p", "LockedHint", "--value"], 2)).is_some_and(|h| h == "yes")
    }

    fn transcribe(&self, audio: &[f32]) -> Result<String, String> {
        let mut stt = self.stt.lock().unwrap_or_else(|e| e.into_inner());
        if stt.is_none() {
            let name = std::env::var("VELOGUARD_STT_MODEL").ok().filter(|n| !n.is_empty() && !n.contains('/')).unwrap_or("base.en".into());
            *stt = Some(Stt::new(&self.models, &self.models.join("whisper").join(&name), &name)?);
        }
        stt.as_ref().map_or(Err("not loaded".into()), |s| s.text(audio))
    }

    fn brain(&self) -> String { state::active(None) }

    /// So "is this network safe?" is answered about this network, not networks
    /// in general. Best effort, a few milliseconds.
    fn facts(&self) -> String {
        let mut facts = vec![];
        let bin = |n: &str| veloguard::guard_home().join("bin").join(n).to_string_lossy().into_owned();
        let net: serde_json::Value = answer(&[&bin("veloguard-netid"), "--json"], 3).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let t = |k: &str| net[k].as_str().unwrap_or("");
        match t("kind") {
            kind @ ("wifi" | "wired") => {
                let trusted = std::fs::read_to_string("/var/lib/veloguard/trusted-ssids").is_ok_and(|l| l.split('\n').any(|l| l == t("key")));
                let what = if kind == "wired" { format!("a wired network “{}”", t("label")) }
                           else { format!("Wi-Fi “{}” (security: {})", t("label"), Some(t("security")).filter(|s| !s.is_empty()).unwrap_or("unknown")) };
                facts.push(format!("on {what}, {}", if trusted { "trusted by the owner" } else { "not marked trusted" }));
            }
            "none" => facts.push("offline".into()),
            _ => {}
        }
        if let Ok(d) = sys::capture(&mut sys::command(&[&bin("veloguard-vpn"), "active"]), None, Some(Duration::from_secs(3))) {
            facts.push(format!("VPN {}", if d.ok() { "on" } else { "off" }));
        }
        facts.join("; ")
    }

    fn context(&self) -> String { memory::pref("voice_context", "") }

    fn ask(&self, brain: &str, system: &str, question: &str, max: u32) -> Result<String, String> {
        ai::get(brain, &state::config_for(brain))?.complete(system, question, max)
    }

    fn speak(&self, p: &speech::Player, text: &str, wanted: &dyn Fn() -> bool) { speech::speak(p, &self.models, text, wanted) }

    fn note(&self, subject: &str, decision: &str, why: &str) {
        if let Err(e) = memory::log_decision("voice", subject, decision, why) { eprintln!("voice: {e}"); }
    }
}

/// On screen, not only in the journal: whoever picked the phrase would otherwise
/// just find it never wakes anything.
fn tell(problem: &str) {
    let what = format!("{problem}. Until you pick another (veloguard setup), say “{}”.", title(DEFAULT_WAKE));
    let _ = answer(&["notify-send", "-a", "VeloGuard", "-i", "audio-input-microphone", "Hey Guard can't listen for your wake phrase", &what], 10);
}

/// The daemon — or, with files, a run over them that prints its events (in real
/// time, unless `fast`).
fn run(files: &[String], fast: bool) -> Result<(), String> {
    let models = voice_models();
    let not_ready = |e: String| format!("engines not ready ({e}) — run: sudo /opt/veloguard/provision/install-voice.sh");
    let (ears, wake, problem) = Models::load(&models).map_err(not_ready)?;
    if let Some(why) = &problem {
        eprintln!("voice: {why} — listening for '{DEFAULT_WAKE}' instead (pick another phrase: veloguard setup)");
        if files.is_empty() { tell(why); }
    }
    let mut mic = if files.is_empty() { Mic::open()? } else { Mic::files(files, fast)? };
    let socket = voice_socket();
    let (out, commands): (Box<dyn Out>, _) = if files.is_empty() {
        let (b, rx) = Bus::open(&socket).map_err(|e| format!("{}: {e}", socket.display()))?;
        (Box::new(b), rx)
    } else { (Box::new(Printed), std::sync::mpsc::channel().1) };
    let (vid, machine) = (VoiceId::yours(), Machine::new(&models));
    // Whisper loads in the background, so the first question isn't the slow one
    let early = machine.clone();
    std::thread::spawn(move || early.transcribe(&silence(0.5)));
    if files.is_empty() {
        println!("VeloGuard voice — wake phrase '{wake}', Voice ID {}; pop-ups on {}", if vid.enrolled() { "on" } else { "not set up" }, socket.display());
    }
    Assistant::new(out, Box::new(machine), ears, vid, wake).run(|| mic.chunk(), &commands);
    if files.is_empty() { Err("the microphone recorder ended".into()) } else { Ok(()) }
}

/// Enroll from recordings (tests, or a person who'd rather record first).
fn enroll(files: &[String]) -> Result<(), String> {
    let (ears, wake, _) = Models::load(&voice_models())?;
    let mut samples = vec![];
    for f in files {
        match sound::heard(f) {
            Ok(a) if ears.says_wake(&a) => samples.push(ears.voice(speech_part(&a))),
            Ok(_) => println!("  {f}: skipped (no '{wake}' heard)"),
            Err(e) => println!("  {e}: skipped"),
        }
    }
    if samples.len() < 3 { return Err("Voice ID needs at least 3 good samples".into()); }
    println!("voice ID: enrolled from {} samples, threshold {:.2}", samples.len(), VoiceId::yours().save(&samples)?);
    Ok(())
}

fn status() {
    let (models, vid, socket) = (voice_models(), VoiceId::yours(), voice_socket());
    println!("wake phrase : '{}'", memory::pref("wake_word", DEFAULT_WAKE));
    println!("voice ID    : {}", if vid.enrolled() { format!("enrolled (threshold {:.2})", vid.threshold) } else { "not set up — veloguard-voice enroll".into() });
    println!("models      : {}", if models.join("lib").is_dir() { models.display().to_string() } else { "missing — sudo /opt/veloguard/provision/install-voice.sh".into() });
    println!("pop-ups     : {} ({})", socket.display(), if socket.exists() { "live" } else { "daemon not running" });
}

/// 0 fine, 1 it can't be spelled, 3 it can but may well not be heard.
fn check(phrase: &str) -> Result<u8, String> {
    let models = voice_models();
    let kws = kws(&models)?;
    match phrase::tokens(phrase, &kws) {
        Ok(t) => {
            println!("{}", t.join(" "));
            let phrase = phrase.trim();
            let Some(n) = spellings(&models, &kws, phrase, t).1 else { return Ok(0) };
            println!("heard {n} of {CLIPS}");
            if n >= 4 { return Ok(0); }
            eprintln!("wake phrase {}: this computer said it {CLIPS} times and heard it {n} times, so it may not wake it", veloguard::pyjson::repr(phrase));
            Ok(3)
        }
        Err(Trouble::Phrase(e)) => { eprintln!("{e}"); Ok(1) }
        Err(Trouble::Other(e)) => Err(e),
    }
}

fn say(text: &str, wav: &str) -> Result<(), String> {
    let m = voice_models();
    let (a, rate) = Tts::new(&m, &m.join("piper/voice.onnx"), false)?.say(text, 1.0)?;
    sound::write_wav(Path::new(wav), &a, rate).map_err(|e| format!("{wav}: {e}"))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let done = match words[..] {
        [] | ["daemon"] => run(&[], false).map(|()| 0),
        ["status"] => { status(); Ok(0) }
        ["test", "--fast", _, ..] => run(&args[2..], true).map(|()| 0),
        ["test", _, ..] => run(&args[1..], false).map(|()| 0),
        ["enroll-files", _, ..] => enroll(&args[1..]).map(|()| 0),
        ["forget"] => { VoiceId::yours().forget(); println!("voice ID: your voiceprint is deleted — any voice wakes VeloGuard again"); Ok(0) }
        ["check-phrase", p] => check(p),
        ["say", text, wav] => say(text, wav).map(|()| 0),
        _ => { eprintln!("{USAGE}"); Ok(2) }
    };
    match done {
        Ok(c) => ExitCode::from(c),
        Err(e) => { eprintln!("voice: {e}"); ExitCode::from(2) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use veloguard::sys::TempDir;

    #[test]
    fn a_wake_problem_is_told_on_screen() {
        if std::env::var_os("VG_TELL").is_some() { return tell("wake phrase 'hey, akira!': letters and spaces only"); }
        let d = TempDir::new("vg-tell-").unwrap();
        let stub = format!("#!/bin/sh\necho \"$*\" > {}\n", d.join("said").display());
        sys::write_file(&d.join("notify-send"), stub.as_bytes(), 0o755).unwrap();
        let o = std::process::Command::new(std::env::current_exe().unwrap()).args(["--exact", "tests::a_wake_problem_is_told_on_screen"])
            .env("PATH", format!("{}:/usr/bin:/bin", d.0.display())).env("VG_TELL", "1").output().unwrap();
        assert!(o.status.success());
        let said = std::fs::read_to_string(d.join("said")).unwrap();
        for part in ["hey, akira!", "Hey Guard", "veloguard setup"] { assert!(said.contains(part), "{said}"); }
    }
}
