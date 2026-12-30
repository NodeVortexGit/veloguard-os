//! veloguard-voice — "Hey Guard", its pop-up and Voice ID.
//!
//! The daemon is `veloguard voice` (guardd/voice.py); this helper is what the
//! pop-ups, the bar's button and the person run. HELP below is its manual.
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::util::{dumps, home, output, which};

const HELP: &str = r#"  veloguard-voice                 # how it stands: wake phrase, Voice ID, models
  veloguard-voice on | off        # start listening for the wake phrase (and at
                                  #   every login) | stop
  veloguard-voice setup           # Voice ID in the pop-up: what it is, then the
                                  #   phrases to say (Voice Match-style)
  veloguard-voice enroll          # the same from a terminal — then only your
                                  #   voice wakes it
  veloguard-voice forget          # delete your voiceprint
  veloguard-voice listen          # ask without the wake phrase (the pop-up's mic)
  veloguard-voice toggle          # the bar's Hey Guard button: the pop-up slides
                                  #   out of the bar and listens — or back in
  veloguard-voice cancel | close  # stop listening | hide the pop-up
  veloguard-voice send CMD        # one command to the listener, quietly (the
                                  #   pop-ups' buttons): listen enroll cancel
                                  #   close forget status
  veloguard-voice stream          # what every pop-up subscribes to: the
                                  #   daemon's events as JSON lines (reconnects)
  veloguard-voice daemon          # the listener itself (veloguard-voice.service)
  veloguard-voice demo            # a stand-in daemon that acts out a question
                                  #   and an enrollment — to see the pop-up
                                  #   (it also relays {"emit": {…}} lines)"#;

fn env_dir(name: &str, otherwise: PathBuf) -> PathBuf {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or(otherwise)
}

fn runtime() -> PathBuf {
    // SAFETY: getuid cannot fail
    let uid = unsafe { libc::getuid() };
    env_dir("XDG_RUNTIME_DIR", format!("/run/user/{uid}").into()).join("veloguard")
}

fn sock() -> PathBuf {
    runtime().join("voice.sock")
}

fn opt_in() -> PathBuf {
    env_dir("XDG_CONFIG_HOME", home().join(".config")).join("veloguard/voice")
}

fn set(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

/// A desktop notification when there's a desktop (the pop-ups' buttons run
/// this), and the terminal either way.
fn note(msg: &str) {
    eprintln!("{msg}");
    if which("notify-send").is_some() && (set("WAYLAND_DISPLAY") || set("DISPLAY")) {
        let _ = Command::new("notify-send").args(["-a", "VeloGuard", "Hey Guard", msg]).status();
    }
}

/// Runs in the terminal, as if typed there: its exit status.
fn call(argv: &[&str]) -> i32 {
    match Command::new(argv[0]).args(&argv[1..]).status() {
        Ok(s) => s.code().unwrap_or(1),
        Err(e) => {
            eprintln!("veloguard-voice: {}: {e}", argv[0]);
            1
        }
    }
}

fn connect() -> std::io::Result<UnixStream> {
    let s = UnixStream::connect(sock())?;
    s.set_write_timeout(Some(Duration::from_secs(2)))?;
    Ok(s)
}

fn send(cmd: &str) -> bool {
    let done = connect().and_then(|mut s| s.write_all(format!("{cmd}\n").as_bytes()));
    if done.is_err() {
        eprintln!("the voice listener isn't running — veloguard-voice on");
    }
    done.is_ok()
}

fn say(line: &str) -> bool {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{line}").and_then(|_| out.flush()).is_ok()
}

/// Forever: the daemon's events, one JSON object per line; while it isn't
/// there, a single {"type":"state","state":"offline"} and quiet retries. Ends
/// with the pop-up that runs it (it may sit in a read for hours).
fn stream() -> i32 {
    // SAFETY: plain prctl/getppid calls, no memory involved
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
        if libc::getppid() == 1 {
            return 0;
        }
    }
    let offline = dumps(&json!({ "type": "state", "state": "offline" }));
    let mut said = false;
    loop {
        let Ok(s) = connect() else {
            if !said && !say(&offline) {
                return 0;
            }
            said = true;
            std::thread::sleep(Duration::from_secs(3));
            continue;
        };
        let mut r = BufReader::new(s);
        let mut line = Vec::new();
        while r.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            if !say(String::from_utf8_lossy(&line).trim_end_matches('\n')) {
                return 0;
            }
            line.clear();
        }
        if !say(&offline) {
            return 0;
        }
        said = true;
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Enrollment from a terminal: the daemon listens, we print its prompts.
fn enroll_terminal() -> i32 {
    let Ok(mut s) = connect() else {
        eprintln!("start the listener first: veloguard-voice on");
        return 1;
    };
    if s.write_all(b"enroll\n").is_err() {
        return 1;
    }
    println!("Voice ID — say each phrase when asked, at a normal distance from the mic.\n");
    for line in BufReader::new(s).lines().map_while(Result::ok) {
        let Ok(ev) = serde_json::from_str::<Value>(&line) else { continue };
        let text = |k: &str, or: &str| ev.get(k).and_then(Value::as_str).unwrap_or(or).to_string();
        let n = |k: &str| ev.get(k).and_then(Value::as_i64).unwrap_or(0);
        match (text("type", "").as_str(), text("status", "").as_str()) {
            ("enroll", "listening") => println!("  [{}/{}] {} …", n("step"), n("of"), text("prompt", "")),
            ("enroll", "ok") => println!("        ✓"),
            ("enroll", "retry") => println!("        {}", text("msg", "once more")),
            ("enroll", "timeout") => {
                println!("\n{}", text("msg", "that took too long"));
                return 1;
            }
            ("enrolled", _) => {
                println!("\nVoice ID is set up: only your voice wakes VeloGuard now.");
                return 0;
            }
            _ => {}
        }
    }
    1
}

/// Ask the desktop's pop-up — GNOME: the VeloGuard extension's (D-Bus);
/// elsewhere the Quickshell one (its IPC). False when none answered. Bounded:
/// a bar's click handler must never hang on a wedged helper.
fn popup(qs: &str, gnome: &str) -> bool {
    let limit = Duration::from_secs(5);
    let desktop = output(&["veloguard-session", "de"], limit).map(|(_, o)| o).unwrap_or_default();
    let method = format!("io.veloguard.Shell.{gnome}");
    let argv: Vec<&str> = if desktop.trim() == "gnome" {
        vec!["gdbus", "call", "--session", "--dest", "org.gnome.Shell", "--object-path", "/io/veloguard/Shell", "--method", &method]
    } else {
        vec!["qs", "-c", "veloguard", "ipc", "call", "voice", qs]
    };
    output(&argv, limit).is_some_and(|(code, _)| code == 0)
}

/// The bar's Hey Guard button: the pop-up out of the bar (listening), or back
/// in. With no pop-up to answer, it still listens.
fn toggle() -> i32 {
    if popup("toggle", "VoiceToggle") || send("listen") {
        return 0;
    }
    note("Hey Guard isn't on — turn it on: veloguard-voice on");
    1
}

fn on() -> i32 {
    if !env_dir("VELOGUARD_VOICE_MODELS", "/opt/veloguard/voice-models".into()).join("kws").is_dir() {
        note("Voice isn't installed yet — run: sudo /opt/veloguard/provision/install-voice.sh");
        return 1;
    }
    let flag = opt_in();
    let _ = flag.parent().map(std::fs::create_dir_all);
    if let Err(e) = std::fs::write(&flag, "on\n") {
        eprintln!("veloguard-voice: {}: {e}", flag.display());
        return 1;
    }
    call(&["systemctl", "--user", "start", "veloguard-voice.service"])
}

// --- the demo -------------------------------------------------------------------
/// Everyone who listens to the stand-in daemon.
#[derive(Clone, Default)]
struct Room(Arc<Mutex<Vec<UnixStream>>>);

impl Room {
    fn emit(&self, ev: Value) {
        let line = dumps(&ev) + "\n";
        let mut c = self.0.lock().unwrap_or_else(|e| e.into_inner());
        c.retain_mut(|s| s.write_all(line.as_bytes()).is_ok());
    }

    fn levels(&self, seconds: f64) {
        let t0 = Instant::now();
        while t0.elapsed().as_secs_f64() < seconds {
            let t = t0.elapsed().as_secs_f64();
            let v = 0.25 + 0.55 * ((t * 5.3).sin() * (t * 1.7).sin()).abs();
            self.emit(json!({ "type": "level", "v": (v * 1000.0).round() / 1000.0 }));
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn question(&self) {
        self.emit(json!({ "type": "state", "state": "listening", "voiceid": true }));
        self.levels(2.6);
        self.emit(json!({ "type": "state", "state": "thinking" }));
        self.emit(json!({ "type": "heard", "text": "is this network safe?" }));
        std::thread::sleep(Duration::from_millis(2200));
        self.emit(json!({ "type": "answer", "brain": "Claude Code",
            "text": "Mostly. You're on “Cafe Guest”, an open Wi-Fi I haven't seen before, so I've switched the VPN on and blocked file sharing until you trust it." }));
        self.emit(json!({ "type": "state", "state": "answer" }));
    }

    fn enroll(&self) {
        for step in 1..=5 {
            let prompt = match step {
                1..=3 => "Say “Hey Guard”",
                4 => "Say “Hey Guard, what's my VPN status?”",
                _ => "Say “Hey Guard, is this network safe?”",
            };
            let ask = || {
                self.emit(json!({ "type": "enroll", "step": step, "of": 5, "prompt": prompt, "status": "listening" }));
                self.levels(1.8);
            };
            ask();
            if step == 2 {
                self.emit(json!({ "type": "enroll", "step": step, "of": 5, "status": "retry", "msg": "I didn't hear “Hey Guard” — once more, please." }));
                ask();
            }
            self.emit(json!({ "type": "enroll", "step": step, "of": 5, "status": "ok" }));
            std::thread::sleep(Duration::from_millis(500));
        }
        self.emit(json!({ "type": "enrolled", "threshold": 0.56 }));
        self.emit(json!({ "type": "state", "state": "idle" }));
    }

    fn client(self, s: UnixStream) {
        if let Ok(mut to) = s.try_clone() {
            // (a `send` client has already hung up: its command is still there to read)
            let hello = json!({ "type": "config", "wake": "hey guard", "voiceid": true, "brain": "Claude Code", "steps": 5 });
            if to.write_all((dumps(&hello) + "\n").as_bytes()).is_ok() {
                self.0.lock().unwrap_or_else(|e| e.into_inner()).push(to);
            }
        }
        for line in BufReader::new(s).lines().map_while(Result::ok) {
            let me = self.clone();
            match line.trim() {
                "listen" => drop(std::thread::spawn(move || me.question())),
                "enroll" => drop(std::thread::spawn(move || me.enroll())),
                "close" | "cancel" => me.emit(json!({ "type": "state", "state": "idle", "dismissed": true })),
                // a test poses the pop-up: {"emit": {…}}
                l if l.starts_with('{') => {
                    if let Some(ev) = serde_json::from_str::<Value>(l).ok().and_then(|v| v.get("emit").filter(|e| e.is_object()).cloned()) {
                        me.emit(ev);
                    }
                }
                _ => {}
            }
        }
    }
}

/// A stand-in daemon on the pop-ups' socket: 'listen' acts out a question,
/// 'enroll' an enrollment. No microphone, no models — for looking at the UI.
fn demo() -> i32 {
    let (dir, path) = (runtime(), sock());
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    let _ = std::fs::remove_file(&path);
    let l = match UnixListener::bind(&path) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("veloguard-voice: {}: {e}", path.display());
            return 1;
        }
    };
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    println!("demo voice daemon on {} — try: veloguard-voice listen | enroll", path.display());
    let room = Room::default();
    for s in l.incoming().map_while(Result::ok) {
        let room = room.clone();
        std::thread::spawn(move || room.client(s));
    }
    0
}

pub fn main(args: &[String]) -> i32 {
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let ok = |b: bool| if b { 0 } else { 1 };
    match args[..] {
        ["-h" | "--help" | "help", ..] => {
            println!("{HELP}");
            0
        }
        ["stream", ..] => stream(),
        [c @ ("listen" | "cancel" | "close"), ..] => ok(send(c)),
        ["send", c @ ("listen" | "enroll" | "cancel" | "close" | "forget" | "status")] => ok(send(c)),
        ["send", ..] => {
            eprintln!("usage: veloguard-voice send listen|enroll|cancel|close|forget|status");
            2
        }
        ["enroll", ..] => enroll_terminal(),
        // Voice ID, in the pop-up — a terminal enrollment when there's no pop-up
        ["setup", ..] => if popup("setup", "ShowVoiceSetup") { 0 } else { enroll_terminal() },
        ["toggle", ..] => toggle(),
        ["daemon", ..] => {
            let e = Command::new("veloguard").arg("voice").exec();
            eprintln!("veloguard-voice: veloguard voice: {e}");
            127
        }
        [] | ["status", ..] => call(&["veloguard", "voice", "status"]),
        ["forget", ..] => {
            // the running listener drops it from memory too; else just the file
            if sock().exists() && send("forget") {
                println!("voice ID: your voiceprint is deleted — any voice wakes VeloGuard again");
                return 0;
            }
            call(&["veloguard", "voice", "forget"])
        }
        ["on", ..] => on(),
        ["off", ..] => {
            let _ = std::fs::remove_file(opt_in());
            call(&["systemctl", "--user", "stop", "veloguard-voice.service"])
        }
        ["demo", ..] => demo(),
        [c, ..] => {
            eprintln!("veloguard-voice: unknown command '{c}' (veloguard-voice --help)");
            2
        }
    }
}
