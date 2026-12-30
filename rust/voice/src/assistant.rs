//! The assistant: one loop over the microphone, a tenth of a second at a time.
//! In silence only the voice activity detector runs; the spotter wakes with
//! speech; Whisper and the brain run on a thread of their own once a question
//! has been heard, so nothing blocks the loop for long.

use crate::bus::Out;
use crate::phrase;
use crate::sound::{self, STEP};
use crate::speech::Player;
use crate::voiceid::VoiceId;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::mpsc::Receiver;
use std::time::Duration;
use veloguard::wizard::title;
use veloguard::{agent_plugins, owner_prompt, state};

const SYSTEM: &str = "You are VeloGuard, the guard of this computer, answering out loud in a small pop-up. A first line starting “Right now:” is \
                      what the guard sees on this computer at this moment; use it when the question is about this machine. Answer in one to \
                      three short sentences of plain text: no markdown, no lists, no code blocks.";

/// Like Voice Match: a handful of samples.
const SAMPLES: usize = 5;
/// Seconds to start talking after the wake phrase; of quiet that end a
/// question; and the longest one.
const WAIT: f64 = 6.0;
const END: f64 = 0.8;
const LONGEST: f64 = 14.0;

/// What listens: the models (the tests: a script).
pub trait Ears {
    /// Is someone speaking?
    fn speech(&mut self, chunk: &[f32]) -> bool;
    /// What was said before no longer counts.
    fn quiet(&mut self);
    /// Speech has begun: listen for the phrase from here, a little before
    /// included. Already heard?
    fn begin(&mut self, before: &[f32]) -> bool;
    fn hears_wake(&mut self, chunk: &[f32]) -> bool;
    /// Does this recording have the wake phrase in it?
    fn says_wake(&self, audio: &[f32]) -> bool;
    /// Whose voice, as numbers.
    fn voice(&self, audio: &[f32]) -> Vec<f32>;
}

/// The rest of the world: what takes seconds, or belongs to the machine.
pub trait Mind: Send + Sync {
    fn locked(&self) -> bool;
    fn transcribe(&self, audio: &[f32]) -> Result<String, String>;
    fn brain(&self) -> String;
    /// What the guard sees right now, in a line.
    fn facts(&self) -> String;
    /// "someone is sleeping": decides whether an answer is spoken.
    fn context(&self) -> String;
    fn ask(&self, brain: &str, system: &str, question: &str, max: u32) -> Result<String, String>;
    fn speak(&self, p: &Player, text: &str, wanted: &dyn Fn() -> bool);
    fn note(&self, subject: &str, decision: &str, why: &str);
}

pub fn label(brain: &str) -> String {
    if state::is_agent(brain) { return agent_plugins::get(brain).map_or(brain.into(), |p| p.label.clone()); }
    match brain { "claude" => "Claude (API)", "ollama" => "Ollama (local)", "snn" => "VeloGuard SNN", "mock" => "no brain", b => b }.into()
}

/// Aloud, given the situation? Empty: yes. The brain sees the nuance (earbuds
/// override "someone is sleeping"). When it can't say: better to answer than to
/// go silent.
fn aloud(m: &dyn Mind, brain: &str) -> bool {
    let c = m.context();
    c.is_empty() || m.ask(brain, "You decide whether a voice assistant should speak ALOUD right now. Consider the situation carefully (e.g. earbuds \
                                  override 'someone is sleeping'). Answer with only YES or NO.", &format!("Situation: {c}\nSpeak aloud?"), 8)
        .map_or(true, |a| a.trim().to_uppercase().starts_with('Y'))
}

struct Shared {
    out: Box<dyn Out>,
    mind: Box<dyn Mind>,
    wake: String,
    /// Bumped by every question and every ✕.
    turn: AtomicU64,
    busy: AtomicBool,
    player: Player,
}

impl Shared {
    fn emit(&self, what: &str, more: Value) { self.out.emit(what, more); }

    /// A question, from its recording to the answer. Nothing more is said for a
    /// turn that was ✕-ed.
    fn think(&self, audio: &[f32], turn: u64) {
        struct Done<'a>(&'a AtomicBool);
        impl Drop for Done<'_> { fn drop(&mut self) { self.0.store(false, SeqCst); } }
        let _done = Done(&self.busy);
        let wanted = || self.turn.load(SeqCst) == turn;
        let emit = |what: &str, more: Value| { if wanted() { self.emit(what, more); } wanted() };
        let note = |state: &str, note: String| emit("state", json!({"state": state, "note": note}));

        if !emit("state", json!({"state": "thinking"})) { return; }
        let text = match self.mind.transcribe(audio) {
            Ok(t) => phrase::strip(&t, &self.wake),
            Err(e) => { note("error", format!("Speech-to-text isn't ready: {e}")); return; }
        };
        if text.is_empty() { note("idle", "I didn't catch that.".into()); return; }
        if !emit("heard", json!({"text": text})) { return; }
        let brain = self.mind.brain();
        if brain == "mock" {
            emit("answer", json!({"text": "I need a brain first — pick one in VeloGuard setup.", "brain": label(&brain)}));
            emit("state", json!({"state": "answer"}));
            return;
        }
        let facts = self.mind.facts();
        let question = if facts.is_empty() { text.clone() } else { format!("Right now: {facts}.\n\n{text}") };
        let reply = match self.mind.ask(&brain, &owner_prompt::with_owner(SYSTEM), &question, 300) {
            Ok(r) => r.trim().to_string(),
            Err(e) => { note("error", format!("{} couldn't answer: {e}", label(&brain))); return; }
        };
        if !emit("answer", json!({"text": reply, "brain": label(&brain)})) { return; }
        let aloud = aloud(&*self.mind, &brain);
        if emit("state", json!({"state": if aloud { "speaking" } else { "answer" }})) && aloud {
            self.mind.speak(&self.player, &reply, &wanted);
            emit("state", json!({"state": "answer"}));
        }
        self.mind.note(veloguard::sys::head(&text, 60), "answered", if aloud { "spoke" } else { "silent" });
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind { Question, Sample(usize) }

/// A recording in progress.
struct Capture { kind: Kind, audio: Vec<f32>, t: f64, spoke: bool, quiet: f64 }

impl Capture {
    fn new(kind: Kind, audio: Vec<f32>) -> Option<Capture> { Some(Capture { kind, audio, t: 0.0, spoke: false, quiet: 0.0 }) }
}

pub struct Assistant<E: Ears> {
    s: Arc<Shared>,
    pub ears: E,
    vid: VoiceId,
    /// The last 2.5 seconds.
    ring: VecDeque<Vec<f32>>,
    samples: Vec<Vec<f32>>,
}

impl<E: Ears> Assistant<E> {
    pub fn new(out: Box<dyn Out>, mind: Box<dyn Mind>, ears: E, vid: VoiceId, wake: String) -> Self {
        let s = Arc::new(Shared { out, mind, wake, turn: AtomicU64::new(0), busy: AtomicBool::new(false), player: Player::default() });
        Assistant { s, ears, vid, ring: VecDeque::new(), samples: vec![] }
    }

    fn emit(&self, what: &str, more: Value) { self.s.emit(what, more); }

    fn busy(&self) -> bool { self.s.busy.load(SeqCst) }

    /// The last `n` chunks as one piece.
    fn last(&self, n: usize) -> Vec<f32> { self.ring.range(self.ring.len().saturating_sub(n)..).flatten().copied().collect() }

    pub fn run(&mut self, mut chunk: impl FnMut() -> Option<Vec<f32>>, commands: &Receiver<String>) {
        self.config();
        self.emit("state", json!({"state": "idle"}));
        let mut cap: Option<Capture> = None;
        let (mut spotting, mut after) = (false, 0.0);
        while let Some(c) = chunk() {
            if self.ring.len() == 25 { self.ring.pop_front(); }
            self.ring.push_back(c.clone());
            for cmd in commands.try_iter() { cap = self.command(&cmd, cap); }
            if let Some(going) = cap.take() {
                cap = self.capture(going, &c);
                if cap.is_none() { self.ears.quiet(); }
                spotting = false;
                continue;
            }
            let speech = self.ears.speech(&c);
            let woke = if spotting { self.ears.hears_wake(&c) } else {
                if !speech { continue; }
                (spotting, after) = (true, 0.0);
                self.ears.begin(&self.last(6))
            };
            after = if speech { 0.0 } else { after + STEP };
            if woke { cap = self.woken(); }
            if woke || after >= 1.0 { spotting = false; } // (a second past the speech: nothing was said)
        }
        while self.busy() { std::thread::sleep(Duration::from_millis(20)); } // the files ended (tests): the last answer may
    }

    fn config(&self) {
        self.emit("config", json!({"wake": self.s.wake, "voiceid": self.vid.enrolled(), "brain": label(&self.s.mind.brain()), "steps": SAMPLES}));
    }

    fn command(&mut self, cmd: &str, cap: Option<Capture>) -> Option<Capture> {
        match cmd {
            "listen" if cap.is_none() && !self.busy() => { let before = self.last(3); return self.listen(before, false); }
            "enroll" if !self.busy() => { self.samples.clear(); return self.sample(1); }
            "cancel" | "close" => {
                // whatever was going on ends here: the recording, the answer still
                // being written (dropped when it comes), the voice mid-sentence
                self.s.turn.fetch_add(1, SeqCst);
                self.s.player.stop();
                self.ears.quiet();
                self.emit("state", json!({"state": "idle", "dismissed": true}));
                return None;
            }
            "forget" => {
                self.vid.forget();
                self.s.mind.note("voice ID", "forgotten", "the owner deleted the voiceprint");
                self.config();
            }
            "status" => self.config(),
            _ => {}
        }
        cap
    }

    fn woken(&mut self) -> Option<Capture> {
        if self.busy() { return None; }
        let said = self.last(20);
        if self.s.mind.locked() { // nothing answers past the lock screen
            self.ring.clear(); // (or the same phrase is heard again in what comes before the next word)
            self.emit("ignored", json!({"reason": "locked"}));
            return None;
        }
        let (ok, alike) = self.vid.accepts(&self.ears.voice(sound::speech_part(&said)));
        self.s.mind.note("wake", if ok { "accepted" } else { "not the owner's voice" }, &format!("similarity {alike:.2} (threshold {:.2})", self.vid.threshold));
        if !ok { // a friend's "hey guard": nothing shows
            self.ring.clear();
            self.emit("ignored", json!({"reason": "voice", "similarity": f64::from((alike * 100.0).round()) / 100.0}));
            return None;
        }
        // the question may already have started ("Hey Guard, what's …"): keep
        // the last second; the wake phrase is cut from the transcript
        let before = self.last(10);
        self.listen(before, self.vid.enrolled())
    }

    /// `verified`: Voice ID matched this wake (the pop-up says so).
    fn listen(&mut self, before: Vec<f32>, verified: bool) -> Option<Capture> {
        self.s.turn.fetch_add(1, SeqCst);
        self.ears.quiet();
        self.emit("state", json!({"state": "listening", "voiceid": self.vid.enrolled(), "verified": verified}));
        Capture::new(Kind::Question, before)
    }

    fn sample(&mut self, step: usize) -> Option<Capture> {
        self.ears.quiet();
        let phrase = title(&self.s.wake);
        let prompt = match step { 4 => format!("Say “{phrase}, what's my VPN status?”"), 5 => format!("Say “{phrase}, is this network safe?”"), _ => format!("Say “{phrase}”") };
        self.emit("enroll", json!({"step": step, "of": SAMPLES, "prompt": prompt, "status": "listening"}));
        Capture::new(Kind::Sample(step), vec![])
    }

    fn capture(&mut self, mut c: Capture, chunk: &[f32]) -> Option<Capture> {
        c.t += STEP;
        let speech = self.ears.speech(chunk);
        let level = f64::from((sound::loudness(chunk) * 12.0).min(1.0));
        self.emit("level", json!({"v": (level * 1000.0).round() / 1000.0}));
        c.audio.extend(chunk); // all of it: the detector confirms speech ~150 ms late
        if speech { (c.spoke, c.quiet) = (true, 0.0); } else if c.spoke { c.quiet += STEP; }
        if !c.spoke && c.t >= if c.kind == Kind::Question { WAIT } else { 10.0 } {
            match c.kind {
                Kind::Question => self.emit("state", json!({"state": "idle", "note": "I didn't catch that."})),
                Kind::Sample(step) => self.emit("enroll", json!({"step": step, "of": SAMPLES, "status": "timeout", "msg": "I didn't hear anything — enrollment stopped."})),
            }
            return None;
        }
        if !(c.spoke && c.quiet >= END || c.t >= LONGEST) { return Some(c); }
        match c.kind {
            Kind::Sample(step) => self.sampled(step, sound::speech_part(&c.audio)),
            Kind::Question => {
                self.s.busy.store(true, SeqCst);
                let (s, turn) = (self.s.clone(), self.s.turn.load(SeqCst));
                std::thread::spawn(move || s.think(sound::speech_part(&c.audio), turn));
                None
            }
        }
    }

    fn sampled(&mut self, step: usize, audio: &[f32]) -> Option<Capture> {
        let voice = if audio.len() as f64 >= 0.6 * crate::sherpa::SR as f64 && self.ears.says_wake(audio) { self.ears.voice(audio) } else { vec![] };
        if voice.is_empty() {
            self.emit("enroll", json!({"step": step, "of": SAMPLES, "status": "retry", "msg": format!("I didn't hear “{}” — once more, please.", title(&self.s.wake))}));
            return self.sample(step);
        }
        self.samples.push(voice);
        self.emit("enroll", json!({"step": step, "of": SAMPLES, "status": "ok"}));
        if step < SAMPLES { return self.sample(step + 1); }
        match self.vid.save(&self.samples) {
            Ok(t) => {
                self.s.mind.note("voice ID", "enrolled", &format!("{SAMPLES} samples, threshold {t:.2}"));
                self.emit("enrolled", json!({"threshold": (f64::from(t) * 100.0).round() / 100.0}));
            }
            Err(e) => self.emit("enroll", json!({"step": step, "of": SAMPLES, "status": "timeout", "msg": format!("Your voiceprint couldn't be saved: {e}")})),
        }
        self.config();
        self.emit("state", json!({"state": "idle"}));
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::CHUNK;
    use std::path::PathBuf;
    use std::sync::{Mutex, mpsc};
    use veloguard::sys::TempDir;

    type Log = Arc<Mutex<Vec<Value>>>;

    struct Heard(Log);
    impl Out for Heard {
        fn emit(&self, what: &str, more: Value) {
            if what == "level" { return; }
            let mut e = more;
            e["type"] = what.into();
            self.0.lock().unwrap().push(e);
        }
    }

    /// Sound by its first number: 0 silence, 1 the wake phrase, 2 other speech,
    /// 3 the phrase in a stranger's voice.
    #[derive(Default)]
    struct Script { spotting: bool }
    impl Script { fn wake(a: &[f32]) -> bool { a.iter().any(|x| *x == 1.0 || *x == 3.0) } }
    impl Ears for Script {
        fn speech(&mut self, c: &[f32]) -> bool { c[0] != 0.0 }
        fn quiet(&mut self) { self.spotting = false; }
        fn begin(&mut self, before: &[f32]) -> bool { self.spotting = true; Script::wake(before) }
        fn hears_wake(&mut self, c: &[f32]) -> bool { assert!(self.spotting); Script::wake(c) }
        fn says_wake(&self, a: &[f32]) -> bool { Script::wake(a) }
        fn voice(&self, a: &[f32]) -> Vec<f32> { if a.contains(&3.0) { vec![0.0, 1.0] } else { vec![1.0, 0.0] } }
    }

    #[derive(Clone)]
    struct World { brain: &'static str, said: Result<String, String>, context: &'static str, locked: bool, asked: Arc<Mutex<Vec<(String, String)>>>, spoken: Arc<Mutex<Vec<String>>>, slow: u64 }
    impl Mind for World {
        fn locked(&self) -> bool { self.locked }
        fn transcribe(&self, _: &[f32]) -> Result<String, String> { std::thread::sleep(Duration::from_millis(self.slow)); self.said.clone() }
        fn brain(&self) -> String { self.brain.into() }
        fn facts(&self) -> String { "VPN on".into() }
        fn context(&self) -> String { self.context.into() }
        fn ask(&self, brain: &str, system: &str, q: &str, _: u32) -> Result<String, String> {
            if system.starts_with("You decide") { return Ok(if q.contains("earbuds") { "YES" } else { "No." }.into()); }
            self.asked.lock().unwrap().push((system.into(), q.into()));
            if brain == "ollama" { Ok(" Включен е. ".into()) } else { Err("offline".into()) }
        }
        fn speak(&self, _: &Player, text: &str, wanted: &dyn Fn() -> bool) { if wanted() { self.spoken.lock().unwrap().push(text.into()); } }
        fn note(&self, _: &str, _: &str, _: &str) {}
    }

    fn world() -> World {
        World { brain: "ollama", said: Ok("Hey Guard, what's my VPN status?".into()), context: "", locked: false, asked: Arc::default(), spoken: Arc::default(), slow: 0 }
    }

    struct Room { a: Assistant<Script>, log: Log, tx: mpsc::Sender<String>, rx: Receiver<String>, _d: TempDir, print: PathBuf }

    fn room(w: World) -> Room {
        let (d, log, (tx, rx)) = (TempDir::new("vg-voice-").unwrap(), Log::default(), mpsc::channel());
        let print = d.join("voiceprint.json");
        Room { a: Assistant::new(Box::new(Heard(log.clone())), Box::new(w), Script::default(), VoiceId::at(print.clone()), "hey guard".into()), log, tx, rx, _d: d, print }
    }

    impl Room {
        /// Tenths of a second of each sound, one after the other.
        fn hear(&mut self, sounds: &[(f32, usize)]) -> Vec<Value> {
            let mut all = sounds.iter().flat_map(|(s, n)| std::iter::repeat_n(vec![*s; CHUNK], *n)).collect::<Vec<_>>().into_iter();
            self.log.lock().unwrap().clear();
            self.a.run(|| all.next(), &self.rx);
            self.log.lock().unwrap().clone()
        }
    }

    fn states(e: &[Value]) -> Vec<String> {
        e.iter().map(|e| match e["type"].as_str().unwrap() { "state" => e["state"].as_str().unwrap().to_string(), t => t.to_string() }).collect()
    }

    #[test]
    fn a_question_from_the_wake_phrase_to_the_answer() {
        let w = world();
        let e = room(w.clone()).hear(&[(0.0, 5), (1.0, 5), (2.0, 10), (0.0, 12)]);
        assert_eq!(states(&e), ["config", "idle", "listening", "thinking", "heard", "answer", "speaking", "answer"]);
        assert_eq!((&e[0]["wake"], &e[0]["voiceid"], &e[0]["brain"]), (&json!("hey guard"), &json!(false), &json!("Ollama (local)")));
        assert_eq!((&e[4]["text"], &e[5]["text"]), (&json!("what's my VPN status?"), &json!("Включен е.")));
        let (system, q) = w.asked.lock().unwrap()[0].clone();
        assert!(system.starts_with(SYSTEM) && q == "Right now: VPN on.\n\nwhat's my VPN status?", "{q}");
        assert_eq!(*w.spoken.lock().unwrap(), ["Включен е."]);
    }

    /// The standing instructions are read from the person's state folder, so this
    /// one runs again in a process of its own, with a folder of its own.
    #[test]
    fn your_standing_instructions_follow_the_rules_whatever_the_brain() {
        let Ok(state) = std::env::var("VG_OWNER_STATE") else {
            let d = TempDir::new("vg-voice-owner-").unwrap();
            std::fs::write(d.join("system-prompt.md"), "Answer in Bulgarian.\n").unwrap();
            let o = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "assistant::tests::your_standing_instructions_follow_the_rules_whatever_the_brain"])
                .env("VG_OWNER_STATE", &d.0).env("VELOGUARD_STATE", &d.0).output().unwrap();
            let said = String::from_utf8_lossy(&o.stdout);
            assert!(o.status.success() && said.contains("1 passed"), "{said}");
            return;
        };
        assert!(!state.is_empty());
        let w = world();
        for brain in ["ollama", "codex"] { room(World { brain, ..w.clone() }).hear(&[(1.0, 3), (2.0, 5), (0.0, 12)]); }
        let asked = w.asked.lock().unwrap();
        assert_eq!(asked.len(), 2);
        assert!(asked[0].0.starts_with(SYSTEM) && asked[0].0.ends_with("Answer in Bulgarian."), "{}", asked[0].0);
        assert_eq!(asked[0].0, asked[1].0);
    }

    #[test]
    fn silence_and_other_talk_wake_nothing() {
        assert_eq!(states(&room(world()).hear(&[(0.0, 30), (2.0, 20), (0.0, 15), (2.0, 5), (0.0, 5)])), ["config", "idle"]);
    }

    #[test]
    fn nothing_after_the_phrase_ends_the_listening() {
        let e = room(world()).hear(&[(1.0, 1), (0.0, 70)]);
        assert_eq!((states(&e), &e[3]["note"]), (vec!["config".into(), "idle".into(), "listening".into(), "idle".into()], &json!("I didn't catch that.")));
    }

    #[test]
    fn quiet_when_someone_sleeps_unless_there_are_earbuds() {
        for (context, end) in [("someone is sleeping", "answer"), ("someone is sleeping, earbuds in", "speaking")] {
            let e = room(World { context, ..world() }).hear(&[(1.0, 3), (2.0, 5), (0.0, 12)]);
            assert_eq!(states(&e)[6], end, "{context}");
        }
    }

    #[test]
    fn what_goes_wrong_is_said() {
        let q = [(1.0, 3), (2.0, 5), (0.0, 12)];
        let last = |w: World| room(w).hear(&q).last().unwrap().clone();
        assert_eq!(last(World { said: Err("model missing".into()), ..world() })["note"], "Speech-to-text isn't ready: model missing");
        assert_eq!(last(World { brain: "claude", ..world() })["note"], "Claude (API) couldn't answer: offline");
        assert_eq!(last(World { said: Ok("Hey Guard.".into()), ..world() })["note"], "I didn't catch that.");
        let e = room(World { brain: "mock", ..world() }).hear(&q);
        assert!(e[e.len() - 2]["text"].as_str().unwrap().contains("need a brain first"));
    }

    #[test]
    fn nothing_answers_past_the_lock_screen() {
        let e = room(World { locked: true, ..world() }).hear(&[(1.0, 1), (2.0, 7), (0.0, 12)]);
        assert_eq!((states(&e), &e[2]["reason"]), (vec!["config".into(), "idle".into(), "ignored".into()], &json!("locked")));
    }

    #[test]
    fn close_ends_the_turn_and_a_late_answer_stays_away() {
        let w = World { slow: 150, ..world() };
        let mut r = room(w.clone());
        // the question is heard and being written down; ✕ comes before it's done
        let mut n = 0;
        let (tx, log) = (r.tx.clone(), r.log.clone());
        r.a.run(|| {
            n += 1;
            if log.lock().unwrap().iter().any(|e| e["state"] == "thinking") { if n < 1000 { n = 1000; tx.send("close".into()).unwrap(); return Some(vec![0.0; CHUNK]); } return None; }
            if n > 900 { std::thread::sleep(Duration::from_millis(1)); }
            Some(vec![if n < 4 { 1.0 } else if n < 9 { 2.0 } else { 0.0 }; CHUNK])
        }, &r.rx);
        let e = log.lock().unwrap().clone();
        assert_eq!(states(&e), ["config", "idle", "listening", "thinking", "idle"], "{e:?}");
        assert_eq!(e[4], json!({"type": "state", "state": "idle", "dismissed": true}));
        assert!(w.asked.lock().unwrap().is_empty() && !r.a.busy());
    }

    #[test]
    fn enrolling_then_only_your_voice() {
        let mut r = room(world());
        r.tx.send("enroll".into()).unwrap();
        let (phrase, pause) = ((1.0, 8), (0.0, 9));
        // the third time something else is said: once more, please
        let e = r.hear(&[phrase, pause, phrase, pause, (2.0, 8), pause, phrase, pause, phrase, pause, phrase, pause]);
        let steps: Vec<String> = e.iter().filter(|e| e["type"] == "enroll").map(|e| format!("{} {}", e["step"], e["status"].as_str().unwrap())).collect();
        assert_eq!(steps, ["1 listening", "1 ok", "2 listening", "2 ok", "3 listening", "3 retry", "3 listening", "3 ok", "4 listening", "4 ok", "5 listening", "5 ok"]);
        assert!(e.iter().any(|e| e["type"] == "enrolled") && r.print.exists());
        let e = r.hear(&[(3.0, 1), (2.0, 9), (0.0, 12)]); // a friend
        assert_eq!((states(&e), &e[2]["reason"]), (vec!["config".into(), "idle".into(), "ignored".into()], &json!("voice")));
        let e = r.hear(&[(1.0, 5), (2.0, 5), (0.0, 12)]);
        assert_eq!((&e[2]["state"], &e[2]["verified"]), (&json!("listening"), &json!(true)));
        r.tx.send("forget".into()).unwrap();
        let e = r.hear(&[(0.0, 1)]);
        assert_eq!((&e.last().unwrap()["type"], &e.last().unwrap()["voiceid"], r.print.exists()), (&json!("config"), &json!(false), false));
    }

    #[test]
    fn the_popups_mic_listens_without_the_phrase() {
        let mut r = room(world());
        r.tx.send("listen".into()).unwrap();
        assert_eq!(states(&r.hear(&[(0.0, 2), (2.0, 6), (0.0, 12)]))[2..5], ["listening", "thinking", "heard"]);
        r.tx.send("listen".into()).unwrap();
        r.tx.send("cancel".into()).unwrap();
        assert_eq!(states(&r.hear(&[(0.0, 80)])), ["config", "idle", "listening", "idle"]);
    }
}
