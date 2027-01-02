//! veloguard-bt-menu pair|connect PATH — pairs or connects one device for the
//! quick panel's Bluetooth page. PATH is BlueZ's object path of the device.
//! It tells the page what to show as JSON, one object per line, and reads the
//! answers as lines on its input.
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::dbus::{self, Bus, Message, Value};

const AGENT: &str = "/io/veloguard/agent";
const DEVICE: &str = "org.bluez.Device1";
/// Pairing: there may be a code to read and type.
const PAIRING: Duration = Duration::from_secs(120);
/// Connecting: BlueZ tries one service after the other, and some never answer.
const CONNECTING: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Question {
    Confirm,
    Pin,
    Number,
}

#[derive(Debug, PartialEq)]
enum Reply {
    Empty,
    Refuse,
    Unknown,
    /// Answered by the person, later.
    Wait(Question),
    /// BlueZ takes its question back.
    Cancel,
}

fn six(code: u32) -> String { format!("{code:06}") }

/// What BlueZ's call to our agent means: what to tell the page, and the reply.
/// `shown` is the code on the screen: DisplayPasskey comes again for every key pressed.
fn agent(call: &Message, device: &str, shown: &mut Option<String>) -> (Option<Json>, Reply) {
    if call.path != AGENT || call.interface != "org.bluez.Agent1" { return (None, Reply::Unknown); }
    match call.member.as_str() {
        "Release" => return (None, Reply::Empty),
        "Cancel" => {
            *shown = None;
            return (Some(json!({"idle": true})), Reply::Cancel);
        }
        "RequestPinCode" | "DisplayPinCode" | "RequestPasskey" | "DisplayPasskey" | "RequestConfirmation" | "RequestAuthorization" | "AuthorizeService" => {}
        _ => return (None, Reply::Unknown),
    }
    let Some(Value::Path(about)) = call.body.first() else { return (None, Reply::Refuse) };
    if about != device { return (None, Reply::Refuse); }
    match (call.member.as_str(), call.body.get(1)) {
        ("RequestPinCode", _) => (Some(json!({"type": "pin"})), Reply::Wait(Question::Pin)),
        ("RequestPasskey", _) => (Some(json!({"type": "number"})), Reply::Wait(Question::Number)),
        ("RequestConfirmation", Some(Value::U32(code))) => (Some(json!({"confirm": six(*code)})), Reply::Wait(Question::Confirm)),
        ("RequestAuthorization" | "AuthorizeService", _) => (None, Reply::Empty),
        ("DisplayPinCode", Some(Value::Str(code))) => {
            *shown = Some(code.clone());
            (Some(json!({"show": code})), Reply::Empty)
        }
        ("DisplayPasskey", Some(Value::U32(code))) => {
            let code = six(*code);
            let news = (shown.as_ref() != Some(&code)).then(|| json!({"show": code}));
            *shown = Some(code);
            (news, Reply::Empty)
        }
        _ => (None, Reply::Refuse),
    }
}

/// The reply's body for the person's answer; None: refuse.
fn answer(question: Question, line: &str) -> Option<Vec<Value>> {
    if line == "no" { return None; }
    match question {
        Question::Confirm => (line == "yes").then(Vec::new),
        // (BlueZ takes 1 to 16 characters)
        Question::Pin => (!line.is_empty() && line.len() <= 16 && !line.contains('\0')).then(|| vec![Value::Str(line.into())]),
        Question::Number => {
            let digits = !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit());
            line.parse().ok().filter(|n| digits && *n <= 999_999).map(|n| vec![Value::U32(n)])
        }
    }
}

/// A failed Pair (`pairing`) or Connect in plain words; None: it's no failure.
fn reason(pairing: bool, name: &str, message: &str) -> Option<&'static str> {
    let name = name.strip_prefix("org.bluez.Error.").unwrap_or(name);
    let says = |what: &str| name.contains(what) || message.contains(what);
    if (pairing && name == "AlreadyExists") || (!pairing && name == "AlreadyConnected") { return None; }
    Some(if says("KeyMissing") || says("key-missing") {
        "It has forgotten this computer. Forget it here too, then pair again"
    } else {
        match name {
            "AuthenticationCanceled" => "Cancelled",
            "AuthenticationRejected" => "The device said no",
            "AuthenticationFailed" => "Wrong code, or the device said no",
            "AuthenticationTimeout" | "ConnectionAttemptFailed" => "No answer. Is it in pairing mode?",
            "InProgress" => "It's busy. Try again in a moment",
            _ if message.contains("busy") => "It's busy. Try again in a moment",
            "NotReady" => "Bluetooth is off",
            "DoesNotExist" | "org.freedesktop.DBus.Error.UnknownObject" | "org.freedesktop.DBus.Error.UnknownMethod" => "It's out of range now",
            "org.freedesktop.DBus.Error.ServiceUnknown" | "org.freedesktop.DBus.Error.NoReply" | "org.freedesktop.DBus.Error.NameHasNoOwner" => "Bluetooth isn't running",
            _ if message.contains("profile-unavailable") => "It has nothing this computer can connect to",
            _ if pairing => "Couldn't pair with it",
            _ => "No answer. Is it on and nearby?",
        }
    })
}

fn say(line: &Json) {
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "{line}").and_then(|()| out.flush());
}

fn done() -> i32 {
    say(&json!({"done": true}));
    0
}

fn failed(why: &str) -> i32 {
    say(&json!({"failed": why}));
    1
}

/// The call whose reply we're waiting for.
#[derive(Clone, Copy)]
enum Step {
    Register,
    Pair,
    Trust,
    Connect,
}

struct Job<'a> {
    bus: Bus,
    device: &'a str,
    pairing: bool,
    step: Step,
    serial: u32,
    end: Instant,
    open: Option<(Message, Question)>,
    shown: Option<String>,
}

impl Job<'_> {
    fn next(&mut self, step: Step) -> io::Result<()> {
        self.step = step;
        if matches!(step, Step::Connect) { self.end = Instant::now() + CONNECTING; }
        self.serial = match step {
            Step::Register => self.bus.call("org.bluez", "/org/bluez", "org.bluez.AgentManager1", "RegisterAgent",
                                            vec![Value::Path(AGENT.into()), Value::Str("KeyboardDisplay".into())])?,
            Step::Pair => self.bus.call("org.bluez", self.device, DEVICE, "Pair", vec![])?,
            Step::Trust => self.bus.call("org.bluez", self.device, "org.freedesktop.DBus.Properties", "Set",
                                         vec![Value::Str(DEVICE.into()), Value::Str("Trusted".into()), Value::Variant(true)])?,
            Step::Connect => self.bus.call("org.bluez", self.device, DEVICE, "Connect", vec![])?,
        };
        Ok(())
    }

    fn refuse(&mut self, call: &Message) -> io::Result<()> { self.bus.refuse(call, "org.bluez.Error.Rejected", "Rejected") }

    /// Some: finished, with this exit code.
    fn hear(&mut self, m: Message) -> io::Result<Option<i32>> {
        if m.kind == dbus::CALL {
            let (line, reply) = agent(&m, self.device, &mut self.shown);
            if matches!(reply, Reply::Wait(_)) && let Some((old, _)) = self.open.take() { self.refuse(&old)?; }
            if let Some(line) = line { say(&line); }
            match reply {
                Reply::Empty => self.bus.reply(&m, vec![])?,
                Reply::Refuse => self.refuse(&m)?,
                Reply::Unknown => self.bus.refuse(&m, "org.freedesktop.DBus.Error.UnknownMethod", "No such method")?,
                Reply::Cancel => {
                    self.open = None;
                    self.bus.reply(&m, vec![])?;
                }
                Reply::Wait(question) => self.open = Some((m, question)),
            }
            return Ok(None);
        }
        if !matches!(m.kind, dbus::RETURN | dbus::ERROR) || m.reply_serial != self.serial { return Ok(None); }
        let why = (m.kind == dbus::ERROR).then(|| {
            let message = match m.body.first() { Some(Value::Str(s)) => s.as_str(), _ => "" };
            reason(self.pairing, &m.error, message)
        }).flatten();
        match (self.step, why) {
            (Step::Register | Step::Pair, Some(why)) => return Ok(Some(failed(why))),
            (Step::Register, None) => self.next(Step::Pair)?,
            (Step::Pair, None) => {
                if self.shown.take().is_some() { say(&json!({"idle": true})); }
                self.next(Step::Trust)?;
            }
            (Step::Trust, _) => self.next(Step::Connect)?,
            // once paired, there may be nothing to connect to (a phone)
            (Step::Connect, Some(why)) if !self.pairing => return Ok(Some(failed(why))),
            (Step::Connect, _) => return Ok(Some(done())),
        }
        Ok(None)
    }

    fn typed(&mut self, line: &str) -> io::Result<()> {
        let Some((call, question)) = self.open.take() else { return Ok(()) };
        say(&json!({"idle": true}));
        self.shown = None;
        match answer(question, line) {
            Some(body) => self.bus.reply(&call, body),
            None => self.refuse(&call),
        }
    }

    /// Nothing came back in time. Once it's paired, a service that doesn't answer is no failure.
    fn late(&self) -> i32 {
        match (self.step, self.pairing) {
            (Step::Connect, true) => done(),
            (Step::Connect, false) => failed("No answer. Is it on and nearby?"),
            _ => failed("No answer in time"),
        }
    }

    fn run(&mut self) -> io::Result<i32> {
        self.next(if self.pairing { Step::Register } else { Step::Connect })?;
        let mut input = Vec::new();
        loop {
            while let Some(m) = self.bus.read()? {
                if let Some(code) = self.hear(m)? { return Ok(code); }
            }
            let left = self.end.saturating_duration_since(Instant::now());
            if left.is_zero() { return Ok(self.late()); }
            let mut ready = [self.bus.as_raw_fd(), 0].map(|fd| libc::pollfd { fd, events: libc::POLLIN, revents: 0 });
            // SAFETY: two entries of our own array, and its length
            if unsafe { libc::poll(ready.as_mut_ptr(), 2, left.as_millis() as i32 + 1) } < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted { continue; }
                return Err(e);
            }
            if ready[1].revents != 0 {
                let mut part = [0u8; 256];
                // SAFETY: descriptor 0, read into our own array of that length
                let n = unsafe { libc::read(0, part.as_mut_ptr().cast(), part.len()) };
                // the page is gone: BlueZ gives the pairing up when we leave the bus
                if n <= 0 { return Ok(1); }
                input.extend_from_slice(&part[..n as usize]);
                while let Some(at) = input.iter().position(|b| *b == b'\n') {
                    let line: Vec<u8> = input.drain(..=at).collect();
                    self.typed(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']))?;
                }
            }
            if ready[0].revents != 0 { self.bus.fill()?; }
        }
    }
}

fn is_device(path: &str) -> bool { path.starts_with("/org/bluez/") && path.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'/') }

pub fn main(args: &[String]) -> i32 {
    let (pairing, device) = match args {
        [what, path] if (what == "pair" || what == "connect") && is_device(path) => (what == "pair", path.as_str()),
        _ => {
            eprintln!("usage: veloguard-bt-menu pair|connect /org/bluez/hci0/dev_XX_XX_XX_XX_XX_XX");
            return 2;
        }
    };
    let end = Instant::now() + PAIRING;
    let run = |bus| Job { bus, device, pairing, step: Step::Connect, serial: 0, end, open: None, shown: None }.run();
    Bus::system().and_then(run).unwrap_or_else(|_| failed("Bluetooth isn't running"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEV: &str = "/org/bluez/hci0/dev_AA_BB_CC_DD_EE_FF";

    fn call(member: &str, rest: &[Value]) -> Message {
        let body = [&[Value::Path(DEV.into())], rest].concat();
        Message { kind: dbus::CALL, path: AGENT.into(), interface: "org.bluez.Agent1".into(), member: member.into(), body, ..Message::default() }
    }

    #[test]
    fn what_bluez_asks_becomes_a_line_for_the_page() {
        let mut shown = None;
        let mut ask = |m: &Message| {
            let (line, reply) = agent(m, DEV, &mut shown);
            (line.map(|l| l.to_string()).unwrap_or_default(), reply)
        };
        assert_eq!(ask(&call("RequestPinCode", &[])), (r#"{"type":"pin"}"#.into(), Reply::Wait(Question::Pin)));
        assert_eq!(ask(&call("RequestPasskey", &[])), (r#"{"type":"number"}"#.into(), Reply::Wait(Question::Number)));
        assert_eq!(ask(&call("RequestConfirmation", &[Value::U32(42)])), (r#"{"confirm":"000042"}"#.into(), Reply::Wait(Question::Confirm)));
        assert_eq!(ask(&call("DisplayPinCode", &[Value::Str("0000".into())])), (r#"{"show":"0000"}"#.into(), Reply::Empty));
        let key = |code, entered| call("DisplayPasskey", &[Value::U32(code), Value::U16(entered)]);
        assert_eq!(ask(&key(7, 0)), (r#"{"show":"000007"}"#.into(), Reply::Empty));
        assert_eq!(ask(&key(7, 1)), (String::new(), Reply::Empty));
        assert_eq!(ask(&call("Cancel", &[])), (r#"{"idle":true}"#.into(), Reply::Cancel));
        assert_eq!(ask(&key(7, 0)).0, r#"{"show":"000007"}"#);
        assert_eq!(ask(&call("RequestAuthorization", &[])), (String::new(), Reply::Empty));
        assert_eq!(ask(&call("AuthorizeService", &[Value::Str("uuid".into())])), (String::new(), Reply::Empty));
        assert_eq!(ask(&call("Release", &[])), (String::new(), Reply::Empty));
        assert_eq!(ask(&call("Other", &[])).1, Reply::Unknown);
        assert_eq!(ask(&Message { interface: "org.freedesktop.DBus.Peer".into(), ..call("Release", &[]) }).1, Reply::Unknown);
        for member in ["RequestPinCode", "DisplayPinCode", "RequestPasskey", "DisplayPasskey", "RequestConfirmation", "RequestAuthorization", "AuthorizeService"] {
            let other = Message { body: vec![Value::Path("/org/bluez/hci0/dev_other".into()), Value::U32(1)], ..call(member, &[]) };
            assert_eq!(ask(&other), (String::new(), Reply::Refuse), "{member}");
        }
    }

    #[test]
    fn the_answer_becomes_a_reply() {
        assert_eq!(answer(Question::Confirm, "yes"), Some(vec![]));
        assert_eq!((answer(Question::Confirm, "no"), answer(Question::Confirm, "maybe"), answer(Question::Pin, "no")), (None, None, None));
        assert_eq!(answer(Question::Pin, "0000"), Some(vec![Value::Str("0000".into())]));
        assert_eq!((answer(Question::Pin, ""), answer(Question::Pin, "12345678901234567")), (None, None));
        assert_eq!(answer(Question::Number, "012345"), Some(vec![Value::U32(12345)]));
        for bad in ["", "1000000", "+5", "12a", "99999999999"] {
            assert_eq!(answer(Question::Number, bad), None, "{bad}");
        }
    }

    #[test]
    fn bluezs_errors_in_plain_words() {
        let bluez = |pairing, name: &str, message| reason(pairing, &format!("org.bluez.Error.{name}"), message);
        assert_eq!((bluez(true, "AlreadyExists", ""), bluez(false, "AlreadyConnected", "")), (None, None));
        for (name, message, want) in [
            ("Failed", "br-connection-key-missing", "It has forgotten this computer. Forget it here too, then pair again"),
            ("AuthenticationCanceled", "", "Cancelled"), ("AuthenticationRejected", "", "The device said no"),
            ("AuthenticationFailed", "", "Wrong code, or the device said no"), ("AuthenticationTimeout", "", "No answer. Is it in pairing mode?"),
            ("ConnectionAttemptFailed", "Page Timeout", "No answer. Is it in pairing mode?"), ("InProgress", "", "It's busy. Try again in a moment"),
            ("Failed", "br-connection-busy", "It's busy. Try again in a moment"), ("NotReady", "", "Bluetooth is off"), ("DoesNotExist", "", "It's out of range now"),
            ("Failed", "br-connection-profile-unavailable", "It has nothing this computer can connect to"), ("Failed", "x", "Couldn't pair with it"),
        ] {
            assert_eq!(bluez(true, name, message), Some(want), "{name} {message}");
        }
        assert_eq!(bluez(false, "Failed", "x"), Some("No answer. Is it on and nearby?"));
        for (name, want) in [("UnknownObject", "It's out of range now"), ("UnknownMethod", "It's out of range now"), ("ServiceUnknown", "Bluetooth isn't running"),
                             ("NoReply", "Bluetooth isn't running"), ("NameHasNoOwner", "Bluetooth isn't running")] {
            assert_eq!(reason(true, &format!("org.freedesktop.DBus.Error.{name}"), ""), Some(want), "{name}");
        }
    }

    #[test]
    fn only_a_devices_path_is_taken() {
        assert!(is_device(DEV));
        assert!(!is_device("/org/bluezz/x") && !is_device("/org/bluez/hci0/dev-1") && !is_device("AA:BB"));
    }
}
