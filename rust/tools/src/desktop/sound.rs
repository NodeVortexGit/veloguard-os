//! veloguard-sound watch|list [--json]|use ID|NAME|next|show — where the sound plays.
//! The session manager goes by priority alone, so a TV plugged in after the
//! earbuds is ignored: `watch` gives the sound to whatever was connected last.
//! It remembers what was chosen before, so when that goes the sound finds its
//! own way back. An output is a card's output port, or a sink with no card
//! (network, virtual). `watch` also keeps the state file the pop-ups read.
use std::collections::{HashMap, HashSet};
use std::io::BufRead;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::{cmd, util};

pub fn main(args: &[String]) -> i32 {
    let call = |what: &str| cmd::ok(&["qs", "-c", "veloguard", "ipc", "call", "sound", what]);
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["watch"] => watch(),
        ["list"] => {
            let all = read().map(|r| r.outputs).unwrap_or_default();
            let width = all.iter().map(|o| o.name.chars().count()).max().unwrap_or(0);
            for o in all { println!("{} {:width$}  {}", if o.active { '*' } else { ' ' }, o.name, o.id); }
            0
        }
        ["list", "--json"] => {
            println!("{}", json(&read().map(|r| r.outputs).unwrap_or_default().iter().collect::<Vec<_>>()));
            0
        }
        // (names and ids have spaces in them: quotes are welcome, not needed)
        ["use", ref which @ ..] if !which.is_empty() => {
            let all = read().map(|r| r.outputs).unwrap_or_default();
            match find(&all, &which.join(" ")) {
                Ok(o) if switch(&o.id) => 0,
                Ok(o) => fail(&format!("{} didn't take the sound", o.name)),
                Err(why) => fail(&why),
            }
        }
        ["next"] => {
            if call("next") { return 0; }
            let all = read().map(|r| r.outputs).unwrap_or_default();
            let next = all.iter().position(|o| o.active).map_or(0, |i| i + 1);
            match all.get(next % all.len().max(1)) {
                Some(o) if switch(&o.id) => 0,
                _ => fail("no other output to switch to"),
            }
        }
        ["show"] => {
            if call("toggle") { return 0; }
            if cmd::out(&["veloguard-session", "de"]) == "gnome"
                && cmd::ok(&["gdbus", "call", "--session", "--dest", "org.gnome.Shell", "--object-path", "/io/veloguard/Shell",
                             "--method", "io.veloguard.Shell.ShowQuickSettings"]) {
                return 0;
            }
            cmd::exec(&["pavucontrol"])
        }
        _ => {
            eprintln!("usage: veloguard-sound watch|list [--json]|use ID|NAME|next|show");
            2
        }
    }
}

fn fail(why: &str) -> i32 {
    eprintln!("veloguard-sound: {why}");
    1
}

/// The output with this id, else the one whose name has the text in it.
fn find<'a>(all: &'a [Output], which: &str) -> Result<&'a Output, String> {
    if let Some(o) = all.iter().find(|o| o.id == which) { return Ok(o); }
    let text = which.to_lowercase();
    let named: Vec<&Output> = all.iter().filter(|o| o.name.to_lowercase().contains(&text)).collect();
    match named[..] {
        [o] => Ok(o),
        [] => Err(format!("no output is called {which}")),
        _ => Err(format!("{which} could be any of: {}", named.iter().map(|o| o.name.as_str()).collect::<Vec<_>>().join(", "))),
    }
}

// --- reading -------------------------------------------------------------------

#[derive(Clone, Debug, Default)]
struct Output {
    id: String,
    name: String,
    kind: &'static str,
    active: bool,
    card: String,
    port: String,
    sink: String,
    bus: String,
    sysfs: String,
    /// when its card was plugged in: µs of CLOCK_MONOTONIC
    plugged: u64,
    /// a jack or a cable that's really in, not merely "who knows"
    sure: bool,
    off: bool,
    /// a socket that's usually empty, on something that isn't there for listening: a game controller's, a microphone's
    aside: bool,
    /// the session manager's own ranking (0: its sink plays on another port now)
    rank: u64,
}

/// For the pop-ups and the TV's Sound page.
fn json(outputs: &[&Output]) -> Value {
    static OWN: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    let own = OWN.get_or_init(|| if veloguard_hw::probe::chassis(Path::new("/sys"), "none") == "laptop" { "laptop" } else { "computer" });
    outputs.iter().map(|o| json!({"id": o.id, "name": o.name, "kind": shown(o, own), "active": o.active})).collect()
}

/// What to draw it as: the computer's own speakers are the computer (`own`), a speaker is one that stands for itself.
fn shown(o: &Output, own: &'static str) -> &'static str {
    let built_in = !o.card.is_empty() && !matches!(o.bus.as_str(), "usb" | "bluetooth");
    if o.kind == "speakers" && built_in { own } else { o.kind }
}

/// (with a comma locale pactl writes 0,00 into its JSON)
fn pactl(args: &[&str]) -> String { cmd::out(&[&["env", "LC_ALL=C.UTF-8", "pactl"], args].concat()) }

/// A volume key: up, down or mute; false for anything else. Never with `wpctl`: it asks the
/// sound server for every card's settings and may quit before the answer. PipeWire (1.6) then
/// keeps the unfinished answer and gives it to everyone: keys that change nothing from then on,
/// or, while the sound server is starting, a card without any output.
pub fn volume_key(key: &str) -> bool {
    let sink = "@DEFAULT_SINK@";
    match key {
        "up" => {
            pactl(&["set-sink-mute", sink, "0"]); // turning it up means wanting to hear it
            pactl(&["set-sink-volume", sink, &louder(level().0)]);
        }
        "down" => { pactl(&["set-sink-volume", sink, "-5%"]); }
        "mute" => { pactl(&["set-sink-mute", sink, "toggle"]); }
        _ => return false,
    }
    true
}

/// One step up, never beyond 100 % (and back to it, if a mixer went further).
fn louder(now: u32) -> String {
    if now > 100 { "100%".into() } else { format!("+{}%", (100 - now).min(5)) }
}

/// How loud it is in percent (the louder side), and whether it's muted.
pub fn level() -> (u32, bool) {
    let volume = pactl(&["get-sink-volume", "@DEFAULT_SINK@"]);
    (loudest(&volume), pactl(&["get-sink-mute", "@DEFAULT_SINK@"]).ends_with("yes"))
}

/// The microphone key. Back comes whether it's on now.
pub fn mic_key() -> bool {
    pactl(&["set-source-mute", "@DEFAULT_SOURCE@", "toggle"]);
    !pactl(&["get-source-mute", "@DEFAULT_SOURCE@"]).ends_with("yes")
}

/// "Volume: front-left: 26214 /  40% / -23.88 dB,   front-right: 29491 /  45% / -20.81 dB …" → 45
fn loudest(line: &str) -> u32 {
    line.split_whitespace().filter_map(|w| w.strip_suffix('%')?.parse().ok()).max().unwrap_or(0)
}

fn listing(what: &str) -> Option<Value> { serde_json::from_str(&pactl(&["-f", "json", "list", what])).ok() }

fn text(v: &Value) -> &str { v.as_str().unwrap_or("") }

fn array(v: &Value) -> &[Value] { v.as_array().map_or(&[], Vec::as_slice) }

fn belongs(sink: &Value, card: &Value) -> bool { !card["properties"]["object.id"].is_null() && sink["properties"]["device.id"] == card["properties"]["object.id"] }

/// The card's sink that plays on this port. (A Bluetooth one's port changes with its codec.)
fn sink_of<'a>(sinks: &'a Value, card: &Value, port: &str) -> Option<&'a Value> {
    let bluetooth = text(&card["properties"]["device.bus"]) == "bluetooth";
    array(sinks).iter().filter(|s| belongs(s, card))
        .find(|s| bluetooth || array(&s["ports"]).is_empty() || array(&s["ports"]).iter().any(|p| p["name"] == port))
}

fn kind(bus: &str, name: &str, port: &str, has_card: bool) -> &'static str {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if matches!(bus, "usb" | "bluetooth") && has(&["bud", "pods", "earphone"]) { return "buds"; }
    match port {
        "HDMI" | "TV" => "tv",
        "Headphones" => "headphones",
        "Headset" | "Handsfree" => "headset",
        "Speaker" | "HiFi" => "speakers",
        "SPDIF" => "digital",
        "Car" => "car",
        _ if has(&["headset"]) => "headset",
        _ if has(&["headphone"]) => "headphones",
        _ if has(&["speaker", "soundbar"]) => "speakers",
        _ if bus == "bluetooth" => "bluetooth",
        _ if bus == "usb" => "usb",
        _ if !has_card => "other",
        _ => "speakers",
    }
}

fn outputs(cards: &Value, sinks: &Value, default: &str) -> Vec<Output> {
    let mut all: Vec<Output> = Vec::new();
    for card in array(cards) {
        let props = &card["properties"];
        let (bus, desc) = (text(&props["device.bus"]), text(&props["device.description"]));
        let off = card["active_profile"] == "off";
        let mut ports: Vec<(&String, &Value)> = card["ports"].as_object().into_iter().flatten()
            .filter(|(name, _)| name.contains("output") || name.starts_with("[Out]")).collect();
        if off && !ports.iter().any(|(_, p)| p["availability"] == "available") { continue; }
        ports.sort_by_key(|(_, p)| std::cmp::Reverse(p["priority"].as_u64()));
        ports.retain(|(name, p)| {
            // every USB card claims a digital output: only a playing one is believed
            let claimed = p["type"] == "SPDIF" && bus == "usb"
                && !array(sinks).iter().any(|s| belongs(s, card) && s["active_port"] == name.as_str());
            p["availability"] != "not available" && p["type"] != "Phone" && !claimed
        });
        if bus == "bluetooth" && !ports.is_empty() {
            let playing = ports.iter().position(|(n, _)| array(sinks).iter().any(|s| belongs(s, card) && s["active_port"] == n.as_str()));
            ports = vec![ports[playing.unwrap_or(0)]];
        }
        for (i, (port, p)) in ports.iter().enumerate() {
            let kind_of = text(&p["type"]);
            let name = if matches!(kind_of, "HDMI" | "TV") {
                Some(text(&p["properties"]["device.product.name"]).trim()).filter(|n| !n.is_empty()).unwrap_or("TV or screen").to_string()
            } else if matches!(bus, "usb" | "bluetooth") {
                if i == 0 { desc.to_string() } else { format!("{desc} ({})", text(&p["description"])) }
            } else {
                text(&p["description"]).to_string()
            };
            let card_name = text(&card["name"]);
            let sink = sink_of(sinks, card, port);
            let plays = sink.is_some_and(|s| bus == "bluetooth" || array(&s["ports"]).is_empty() || s["active_port"] == port.as_str());
            all.push(Output {
                id: if bus == "bluetooth" { card_name.into() } else { format!("{card_name} {port}") },
                kind: kind(bus, &name, kind_of, true),
                name,
                active: plays && sink.is_some_and(|s| s["name"] == default),
                card: card_name.into(),
                port: (*port).clone(),
                sink: sink.map_or("", |s| text(&s["name"])).into(),
                bus: bus.into(),
                sysfs: text(&props["sysfs.path"]).into(),
                plugged: text(&props["device.plugged.usec"]).parse().unwrap_or(0),
                sure: p["availability"] == "available",
                off,
                aside: bus == "usb" && desc.to_lowercase().split(|c: char| !c.is_alphanumeric()).any(|w| matches!(w, "microphone" | "mic")),
                rank: sink.filter(|_| plays).and_then(|s| text(&s["properties"]["priority.session"]).parse().ok()).unwrap_or(0),
            });
        }
    }
    let builtin = |o: &Output| !matches!(o.bus.as_str(), "usb" | "bluetooth");
    let names: Vec<String> = all.iter().filter(|o| builtin(o)).map(|o| o.name.clone()).collect();
    for o in all.iter_mut().filter(|o| builtin(o)) {
        if names.iter().filter(|n| **n == o.name).count() < 2 { continue; }
        if let Some(card) = array(cards).iter().find(|c| c["name"] == o.card.as_str()) {
            o.name = format!("{} ({})", o.name, text(&card["properties"]["device.description"]));
        }
    }
    // (auto_null: the "Dummy Output" that stands in when there's nothing at all)
    for s in array(sinks).iter().filter(|s| s["properties"]["device.id"].is_null() && s["name"] != "auto_null") {
        let (id, name) = (text(&s["name"]), text(&s["description"]));
        all.push(Output { id: id.into(), name: name.into(), kind: kind("", name, "", false), active: id == default, sink: id.into(), ..Output::default() });
    }
    // (pro-audio's sinks have no ports: don't call every port of that card active)
    if let Some(first) = all.iter().position(|o| o.active) { for o in &mut all[first + 1..] { o.active = false; } }
    all
}

/// One look at the machine.
#[derive(Default)]
struct Reading {
    cards: Vec<String>,
    outputs: Vec<Output>,
    /// external screens connected
    screens: usize,
    /// CLOCK_MONOTONIC, seconds: it stands still while the computer sleeps
    mono: f64,
    /// CLOCK_BOOTTIME − CLOCK_MONOTONIC: grows by the time slept
    slept: f64,
}

fn clock(id: libc::clockid_t) -> f64 {
    // SAFETY: clock_gettime fills the struct we own; zeroed is a valid timespec
    let t = unsafe {
        let mut t: libc::timespec = std::mem::zeroed();
        libc::clock_gettime(id, &mut t);
        t
    };
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

fn screens() -> usize {
    std::fs::read_dir("/sys/class/drm").into_iter().flatten().flatten().filter(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        name.contains('-') && !["eDP", "LVDS", "DSI"].iter().any(|inside| name.contains(inside))
            && std::fs::read_to_string(e.path().join("status")).is_ok_and(|s| s.trim() == "connected")
    }).count()
}

/// A joystick somewhere below (links aren't followed: /sys goes round in circles).
fn joystick(dir: &Path, depth: u32) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let name = e.file_name();
        name.to_str().and_then(|n| n.strip_prefix("js")).is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            || depth > 1 && e.file_type().is_ok_and(|t| t.is_dir()) && joystick(&e.path(), depth - 1)
    })
}

fn read() -> Option<Reading> {
    let (cards, sinks) = (listing("cards")?, listing("sinks")?);
    let mut all = outputs(&cards, &sinks, &pactl(&["get-default-sink"]));
    for o in all.iter_mut().filter(|o| o.bus == "usb") {
        // …/1-2/1-2:1.0/sound/card1: the whole USB device is 1-2
        o.aside |= Path::new(&format!("/sys{}", o.sysfs)).ancestors().nth(3)
            .is_some_and(|device| device.starts_with("/sys/devices") && joystick(device, 6));
    }
    let mono = clock(libc::CLOCK_MONOTONIC);
    Some(Reading {
        cards: array(&cards).iter().map(|c| text(&c["name"]).to_string()).collect(),
        outputs: all,
        screens: screens(),
        mono,
        slept: clock(libc::CLOCK_BOOTTIME) - mono,
    })
}

/// A reading in the middle of a change has nowhere to play: look again.
fn settled() -> Option<Reading> {
    let mut r = read();
    for _ in 0..5 {
        if r.as_ref().is_some_and(|r| r.outputs.iter().any(|o| o.active)) { break; }
        cmd::sleep(0.3);
        r = read();
    }
    r
}

// --- switching -----------------------------------------------------------------

/// The profile that has this port: keep the microphone side as it is, if one can.
fn profile<'a>(card: &Value, port: &'a Value) -> Option<&'a str> {
    let input = |p: &str| p.split_once("input:").map(|(_, i)| i.to_string());
    let current = input(text(&card["active_profile"]));
    array(&port["profiles"]).iter().map(text)
        .filter(|p| card["profiles"][*p]["available"] == true)
        .max_by_key(|p| (current.is_some() && input(p) == current, card["profiles"][*p]["priority"].as_u64()))
}

fn players(state: &str) -> Vec<String> {
    cmd::out(&["playerctl", "-a", "status", "-f", "{{playerInstance}} {{status}}"]).lines()
        .filter_map(|l| l.rsplit_once(' ').filter(|(_, s)| *s == state).map(|(p, _)| p.to_string())).collect()
}

/// Play on this output from now on. True when it does.
fn switch(id: &str) -> bool {
    let (Some(cards), Some(sinks)) = (listing("cards"), listing("sinks")) else { return false };
    let default = pactl(&["get-default-sink"]);
    let Some(o) = outputs(&cards, &sinks, &default).into_iter().find(|o| o.id == id) else { return false };
    let old = array(&sinks).iter().find(|s| s["name"] == default.as_str()).and_then(|s| s["index"].as_u64());
    let card = array(&cards).iter().find(|c| c["name"] == o.card.as_str());
    let (mut playing, mut changed) = (Vec::new(), false);
    if let Some(card) = card {
        let port = &card["ports"][&o.port];
        let fits = array(&port["profiles"]).iter().any(|p| *p == card["active_profile"]);
        if !fits && let Some(p) = profile(card, port) {
            playing = players("Playing");
            pactl(&["set-card-profile", &o.card, p]);
            changed = true;
        }
    }
    // a new profile's sink takes a moment
    let mut sinks = sinks;
    let mut found = None;
    for _ in 0..40 {
        found = match card {
            Some(card) => sink_of(&sinks, card, &o.port).cloned(),
            None => array(&sinks).iter().find(|s| s["name"] == o.sink.as_str()).cloned(),
        };
        if found.is_some() { break; }
        cmd::sleep(0.1);
        sinks = listing("sinks").unwrap_or_default();
    }
    let Some(sink) = found else { return false };
    let name = text(&sink["name"]);
    if sink["active_port"] != o.port.as_str() && array(&sink["ports"]).iter().any(|p| p["name"] == o.port.as_str()) {
        pactl(&["set-sink-port", name, &o.port]);
    }
    pactl(&["set-default-sink", name]);
    // a program pinned to the old output once would stay there
    if let Some(old) = old.filter(|i| Some(*i) != sink["index"].as_u64()) {
        for line in pactl(&["list", "short", "sink-inputs"]).lines() {
            let mut column = line.split('\t');
            if let (Some(stream), Some(on)) = (column.next(), column.next()) && on.parse() == Ok(old) {
                pactl(&["move-sink-input", stream, name]);
            }
        }
    }
    // the players were paused because their sink went: here it was only replaced
    if changed && !playing.is_empty() {
        cmd::sleep(0.5);
        for p in players("Paused").iter().filter(|p| playing.contains(p)) { cmd::ok(&["playerctl", "-p", p, "play"]); }
    }
    (0..10).any(|i| {
        if i > 0 { cmd::sleep(0.1); }
        read().is_some_and(|r| r.outputs.iter().any(|o| o.id == id && o.active))
    })
}

// --- the rule ------------------------------------------------------------------

/// What one reading can't tell.
#[derive(Default)]
struct Memory {
    /// when the watch started (CLOCK_MONOTONIC): at login the session manager lists what was there all along one by one
    start: f64,
    /// each card (or cardless sink): since when, and whether it has had an output
    cards: HashMap<String, (f64, bool)>,
    /// screens that only went to sleep
    asleep: HashSet<String>,
    /// outputs that went: when, and the time slept until just before
    gone: HashMap<String, (f64, f64)>,
    /// outputs that have played, the latest last
    played: Vec<String>,
}

fn key(o: &Output) -> &str { if o.card.is_empty() { &o.id } else { &o.card } }

impl Memory {
    fn update(&mut self, before: Option<&Reading>, now: &Reading) {
        self.cards.retain(|c, _| now.cards.contains(c) || now.outputs.iter().any(|o| key(o) == c));
        for c in &now.cards { self.cards.entry(c.clone()).or_insert((now.mono, false)); }
        for o in &now.outputs { self.cards.entry(key(o).into()).or_insert((now.mono, false)).1 = true; }
        let here = |id: &str| now.outputs.iter().any(|o| o.id == id);
        self.asleep.retain(|id| !here(id) && now.cards.iter().any(|c| id.starts_with(c.as_str())));
        self.gone.retain(|id, (when, _)| !here(id) && now.mono - *when < 30.0);
        let Some(before) = before else { return };
        if now.screens < before.screens { self.asleep.clear(); }
        for o in before.outputs.iter().filter(|o| !here(&o.id)) {
            if o.kind == "tv" && now.cards.contains(&o.card) && now.screens == before.screens { self.asleep.insert(o.id.clone()); }
            self.gone.insert(o.id.clone(), (now.mono, before.slept));
        }
    }

    fn heard(&mut self, now: &Reading) {
        let Some(o) = now.outputs.iter().find(|o| o.active) else { return };
        self.played.retain(|id| *id != o.id);
        self.played.push(o.id.clone());
    }
}

/// The output that was really just connected, if one was.
fn newcomer<'a>(memory: &Memory, before: &Reading, now: &'a Reading) -> Option<&'a Output> {
    now.outputs.iter().filter(|o| {
        if before.outputs.iter().any(|b| b.id == o.id) || o.card.is_empty() || o.kind == "digital" || o.aside { return false; }
        if memory.asleep.contains(&o.id) { return false; }
        // back with the computer's own sleep
        if memory.gone.get(&o.id).is_some_and(|(when, slept)| now.mono - when < 30.0 && now.slept - slept > 1.0) { return false; }
        match memory.cards.get(&o.card) {
            // a card that's known: only a jack or a cable, once the card has settled
            Some(&(since, had)) if had || now.mono - since >= 3.0 => o.sure && now.mono - since >= 3.0,
            _ => o.bus == "bluetooth" || o.plugged as f64 > memory.start * 1e6,
        }
    })
    .min_by_key(|o| match o.kind { "headphones" | "buds" | "headset" => 0, "tv" => 1, _ => 2 })
}

/// What played is gone: back to what played before it. The session manager does that
/// by itself between sinks. It can't where two outputs share a card: in many laptops
/// the headphones and a TV need different profiles, so out of the headphones it only
/// finds the speakers, with the TV still there.
fn before_that<'a>(memory: &Memory, before: Option<&Reading>, now: &'a Reading) -> Option<&'a Output> {
    let here = |id: &str| now.outputs.iter().find(|o| o.id == id);
    let went = before?.outputs.iter().find(|o| o.active)?;
    if here(&went.id).is_some() { return None; }
    memory.played.iter().rev().find_map(|id| here(id)).filter(|o| !o.active && !o.aside)
}

/// The session manager ranks any USB card above the speakers, so a controller's or
/// a microphone's empty socket gets the sound when it's plugged in, when what played
/// is gone, or at startup. Unless someone picked it (there's a headset in it), the
/// sound belongs to what played before, or else to the first in line of the others.
fn astray<'a>(before: Option<&Reading>, now: &'a Reading, picked: impl Fn(&str) -> bool) -> Option<&'a Output> {
    let here = now.outputs.iter().find(|o| o.active && o.aside)?;
    if picked(&here.sink) { return None; }
    let was = |o: &Output| before.is_some_and(|b| b.outputs.iter().any(|b| b.active && b.id == o.id));
    now.outputs.iter().filter(|o| !o.aside && (was(o) || o.rank > 0)).max_by_key(|o| (was(o), o.rank))
}

/// Has anyone ever picked this sink? The session manager has the last choice at
/// once, and all of them, so that it can go back, a moment later in its state.
fn picked(sink: &str) -> bool {
    let key = "default.configured.audio.sink";
    let state = cmd::env("XDG_STATE_HOME").map(PathBuf::from)
        .or_else(|| cmd::env("HOME").map(|h| Path::new(&h).join(".local/state"))).unwrap_or_default();
    std::fs::read_to_string(state.join("wireplumber/default-nodes")).unwrap_or_default().lines()
        .any(|l| l.starts_with(key) && l.split_once('=').is_some_and(|(_, v)| v == sink))
        || cmd::out(&["pw-metadata", "-n", "default", "0", key]).contains(&format!("\"{sink}\""))
}

/// A new card may still be without a profile: one that stays off was switched off on purpose.
fn wakes(card: &str) -> bool {
    (0..15).any(|_| {
        cmd::sleep(0.1);
        listing("cards").is_some_and(|c| array(&c).iter().any(|c| c["name"] == card && c["active_profile"] != "off"))
    })
}

// --- the state file for the pop-ups --------------------------------------------

#[derive(Default)]
struct Shown {
    at: u64,
    why: &'static str,
    what: String,
    /// the active output's id and name
    active: Option<(String, String)>,
    line: String,
}

impl Shown {
    /// The new line, when there's something new to say. `returned`: we set it right ourselves.
    fn say(&mut self, outputs: &[&Output], connected: Option<&str>, returned: bool, ms: u64) -> Option<String> {
        let active = outputs.iter().find(|o| o.active);
        let event = if self.line.is_empty() {
            Some(("", String::new()))
        } else {
            match (&self.active, active) {
                (_, Some(a)) if connected == Some(a.id.as_str()) => Some(("connected", a.name.clone())),
                (Some((id, name)), Some(a)) if *id != a.id => match outputs.iter().any(|o| o.id == *id) {
                    true if returned => None,
                    true => Some(("switched", String::new())),
                    false => Some(("gone", name.clone())),
                },
                _ => None,
            }
        };
        if let Some((why, what)) = event { (self.at, self.why, self.what) = (ms, why, what); }
        if let Some(a) = active { self.active = Some((a.id.clone(), a.name.clone())); }
        let line = format!("{{\"at\":{},\"why\":{},\"what\":{},\"outputs\":{}}}\n", self.at, json!(self.why), json!(self.what), json(outputs));
        if line == self.line { return None; }
        self.line.clone_from(&line);
        Some(line)
    }
}

fn publish(memory: &Memory, r: &Reading, connected: Option<&str>, returned: bool, shown: &mut Shown) {
    let mut list: Vec<&Output> = r.outputs.iter().collect();
    // built-in cards first, then by when they appeared
    let since = |o: &Output| memory.cards.get(key(o)).map_or(r.mono, |c| c.0);
    list.sort_by(|a, b| {
        let other = |o: &Output| o.card.is_empty() || matches!(o.bus.as_str(), "usb" | "bluetooth");
        other(a).cmp(&other(b)).then(since(a).total_cmp(&since(b)))
    });
    let Some(line) = shown.say(&list, connected, returned, (util::now() * 1000.0) as u64) else { return };
    let Some(runtime) = cmd::env("XDG_RUNTIME_DIR") else { return };
    let dir = Path::new(&runtime).join("veloguard");
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    if let Err(e) = util::write_atomic(&dir.join("sound.json"), &line, 0o600) { eprintln!("veloguard-sound: {e}"); }
}

fn watch() -> i32 {
    let mut subscribe = Command::new("pactl");
    let Ok(mut child) = subscribe.arg("subscribe").env("LC_ALL", "C.UTF-8").stdin(Stdio::null()).stdout(Stdio::piped()).spawn() else {
        return fail("pactl can't be started");
    };
    let Some(pipe) = child.stdout.take() else { return 1 };
    let (tell, events) = mpsc::channel();
    std::thread::spawn(move || {
        for line in std::io::BufReader::new(pipe).lines().map_while(Result::ok) {
            // not "client": our own pactl calls make those, and counting them would never end
            if [" on card #", " on sink #", " on server #"].iter().any(|w| line.contains(w)) && tell.send(()).is_err() { break; }
        }
    });
    let mut memory = Memory { start: clock(libc::CLOCK_MONOTONIC), ..Memory::default() };
    let (mut before, mut shown): (Option<Reading>, Shown) = (None, Shown::default());
    loop {
        if let Some(now) = settled() {
            let new = before.as_ref().and_then(|b| newcomer(&memory, b, &now));
            let chosen = new.filter(|o| (!o.off || wakes(&o.card)) && switch(&o.id)).map(|o| o.id.clone());
            let returned = chosen.is_none()
                && before_that(&memory, before.as_ref(), &now).or_else(|| astray(before.as_ref(), &now, picked)).is_some_and(|o| switch(&o.id));
            memory.update(before.as_ref(), &now);
            // (`now` stays what the next reading is compared with: whatever came while we switched is still news)
            let after = if returned || chosen.is_some() { settled() } else { None };
            let then = after.as_ref().unwrap_or(&now);
            memory.heard(then);
            publish(&memory, then, chosen.as_deref(), returned, &mut shown);
            before = Some(now);
        }
        if events.recv().is_err() { break; }
        // one plug makes a burst of them
        let end = Instant::now() + Duration::from_secs(1);
        while Instant::now() < end && events.recv_timeout(Duration::from_millis(200)).is_ok() {}
    }
    // the sound server went away: the service starts us again with the new one
    let _ = child.wait();
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_step_louder_ends_at_100() {
        assert_eq!([0, 40, 97, 100, 130].map(louder), ["+5%", "+5%", "+3%", "+0%", "100%"]);
        let both = "Volume: front-left: 26214 /  40% / -23.88 dB,   front-right: 29491 /  45% / -20.81 dB\n        balance 0.11";
        assert_eq!([loudest(both), loudest("Volume: mono: 0 /   0% / -inf dB"), loudest("")], [45, 0, 0]);
    }

    fn port(kind: &str, available: &str, description: &str, profiles: &[&str]) -> Value {
        json!({"type": kind, "availability": available, "description": description, "priority": 100, "profiles": profiles, "properties": {}})
    }

    fn card(id: u32, name: &str, bus: &str, description: &str, ports: Value) -> Value {
        json!({"name": name, "active_profile": "on", "profiles": {}, "ports": ports,
               "properties": {"object.id": id.to_string(), "device.bus": bus, "device.description": description, "device.plugged.usec": "900000000"}})
    }

    fn sink(name: &str, card: u32, active: &str, ports: &[&str]) -> Value {
        let ports: Vec<Value> = ports.iter().map(|p| json!({"name": p})).collect();
        json!({"name": name, "description": name, "active_port": active, "ports": ports, "properties": {"device.id": card.to_string()}})
    }

    fn built_in() -> Value {
        card(49, "alsa_card.pci", "pci", "Built-in Audio", json!({
            "analog-input-mic": port("Mic", "availability unknown", "Microphone", &[]),
            "analog-output-speaker": port("Speaker", "availability unknown", "Speakers", &[])}))
    }

    fn usb(id: u32, name: &str, description: &str) -> Value {
        card(id, name, "usb", description, json!({
            "analog-output": port("Analog", "availability unknown", "Analog Output", &[]),
            "iec958-stereo-output": port("SPDIF", "availability unknown", "Digital Output (S/PDIF)", &[])}))
    }

    fn brief(all: &[Output]) -> Vec<(&str, &str, bool)> { all.iter().map(|o| (o.name.as_str(), o.kind, o.active)).collect() }

    #[test]
    fn a_built_in_card() {
        let mut s = sink("s", 49, "analog-output-speaker", &["analog-output-speaker"]);
        s["properties"]["priority.session"] = json!("1009");
        let all = outputs(&json!([built_in()]), &json!([s]), "s");
        assert_eq!(brief(&all), [("Speakers", "speakers", true)]);
        assert_eq!((all[0].id.as_str(), all[0].rank), ("alsa_card.pci analog-output-speaker", 1009));
        s["active_port"] = json!("analog-output-headphones");
        assert_eq!(outputs(&json!([built_in()]), &json!([s]), "s")[0].rank, 0);
    }

    #[test]
    fn an_old_laptop_changes_profile_and_keeps_the_microphone() {
        let both = ["output:analog-stereo", "output:analog-stereo+input:analog-stereo"];
        let hdmi = ["output:hdmi-stereo", "output:hdmi-stereo+input:analog-stereo"];
        let mut tv = port("HDMI", "available", "HDMI / DisplayPort", &hdmi);
        tv["properties"] = json!({"device.product.name": "LG TV"});
        let mut c = card(49, "alsa_card.pci", "pci", "Built-in Audio", json!({
            "analog-output-speaker": port("Speaker", "availability unknown", "Speakers", &both),
            "analog-output-headphones": port("Headphones", "not available", "Headphones", &both),
            "hdmi-output-0": tv}));
        c["active_profile"] = json!("output:analog-stereo+input:analog-stereo");
        for (name, priority) in both.iter().chain(&hdmi).zip([6500, 6565, 5900, 5865]) {
            c["profiles"][*name] = json!({"available": true, "priority": priority});
        }
        // (the plain output:hdmi-stereo ranks higher here, and would drop the microphone)
        assert_eq!(profile(&c, &c["ports"]["hdmi-output-0"]), Some("output:hdmi-stereo+input:analog-stereo"));
        c["profiles"]["output:hdmi-stereo+input:analog-stereo"]["available"] = json!(false);
        assert_eq!(profile(&c, &c["ports"]["hdmi-output-0"]), Some("output:hdmi-stereo"));
        let all = outputs(&json!([c]), &json!([sink("s", 49, "analog-output-speaker", &["analog-output-speaker"])]), "s");
        let mut got = brief(&all);
        got.sort();
        assert_eq!(got, [("LG TV", "tv", false), ("Speakers", "speakers", true)]);
    }

    #[test]
    fn ucm_names_and_two_cards_with_the_same() {
        let ucm = |id, name: &str, desc: &str| card(id, name, "pci", desc, json!({
            "[Out] Speaker": port("Speaker", "availability unknown", "Speaker", &[]),
            "[Out] HDMI1": port("HDMI", "available", "HDMI 1", &[]),
            "[Out] Handset": port("Phone", "availability unknown", "Handset", &[]),
            "[In] Mic1": port("Mic", "available", "Microphone", &[])}));
        let mut got: Vec<String> = outputs(&json!([ucm(1, "a", "One"), ucm(2, "b", "Two")]), &json!([]), "").into_iter().map(|o| o.name).collect();
        got.sort();
        assert_eq!(got, ["Speaker (One)", "Speaker (Two)", "TV or screen (One)", "TV or screen (Two)"]);
    }

    #[test]
    fn a_bluetooth_headset_is_one_output_whatever_its_port() {
        let c = card(70, "bluez_card.AA", "bluetooth", "WH-1000XM5", json!({
            "headset-output": port("Headset", "available", "Headset", &[]),
            "headphone-output": port("Headphones", "available", "Headphones", &[])}));
        let all = outputs(&json!([c]), &json!([sink("bt", 70, "headphone-output", &["headphone-output"])]), "bt");
        assert_eq!(brief(&all), [("WH-1000XM5", "headphones", true)]);
        assert_eq!((all[0].id.as_str(), all[0].port.as_str()), ("bluez_card.AA", "headphone-output"));
    }

    #[test]
    fn usb_cards_claim_a_digital_output_nobody_has() {
        let cards = json!([usb(62, "a", "Galaxy Buds"), usb(68, "b", "USB Audio")]);
        let net = json!({"name": "net", "description": "Кухня Speaker", "ports": [], "properties": {}});
        let nothing = json!({"name": "auto_null", "description": "Dummy Output", "ports": [], "properties": {}});
        let all = outputs(&cards, &json!([sink("x", 62, "analog-output", &["analog-output"]), net, nothing]), "net");
        assert_eq!(brief(&all), [("Galaxy Buds", "buds", false), ("USB Audio", "usb", false), ("Кухня Speaker", "speakers", true)]);
        assert_eq!(find(&all, "кухня").map(|o| o.id.as_str()), Ok("net"));
        assert!(find(&all, "u").is_err() && find(&all, "nothing").is_err());
        for (bus, name, port, card, want) in [("pci", "iPod dock", "", true, "speakers"), ("", "Tunnel", "", false, "other"),
                                              ("bluetooth", "Box", "", true, "bluetooth"), ("usb", "Soundbar", "", true, "speakers"),
                                              ("usb", "Podcaster", "", true, "usb"), ("bluetooth", "Ana's AirPods", "Headset", true, "buds")] {
            assert_eq!(kind(bus, name, port, card), want, "{name}");
        }
    }

    #[test]
    fn the_computers_own_speakers_look_like_the_computer() {
        let drawn = |card, bus, kind| shown(&out(card, bus, kind), "laptop");
        assert_eq!([drawn("c", "pci", "speakers"), drawn("c", "", "speakers"), drawn("c", "pci", "tv")], ["laptop", "laptop", "tv"]);
        assert_eq!([drawn("c", "bluetooth", "speakers"), drawn("c", "usb", "speakers"), drawn("", "", "speakers")], ["speakers"; 3]);
    }

    // --- the rule

    fn out(card: &str, bus: &str, kind: &'static str) -> Output {
        Output { id: format!("{card} {kind}"), card: card.into(), bus: bus.into(), kind, plugged: 900_000_000, ..Output::default() }
    }

    struct Watch { memory: Memory, last: Reading }

    impl Watch {
        fn new(outputs: &[Output]) -> Watch {
            let mut w = Watch { memory: Memory { start: 100.0, ..Memory::default() }, last: Reading::default() };
            let first = reading(outputs, 100.0);
            w.memory.update(None, &first);
            w.last = first;
            w
        }
        /// What would be chosen.
        fn see(&mut self, now: Reading) -> Option<String> {
            let got = newcomer(&self.memory, &self.last, &now).map(|o| o.id.clone());
            self.memory.update(Some(&self.last), &now);
            self.last = now;
            got
        }
    }

    fn reading(outputs: &[Output], mono: f64) -> Reading {
        let mut cards: Vec<String> = outputs.iter().map(|o| o.card.clone()).collect();
        cards.push("pci".into());
        Reading { cards, outputs: outputs.to_vec(), screens: 1, mono, slept: 0.0 }
    }

    fn speakers() -> Output { out("pci", "pci", "speakers") }

    /// on the same card, but not what it plays on now
    fn tv_off() -> Output { out("pci", "pci", "tv") }

    #[test]
    fn the_newest_gets_the_sound() {
        let (buds, tv) = (out("bluez_card.A", "bluetooth", "buds"), out("tv", "usb", "tv"));
        let mut w = Watch::new(&[speakers()]);
        assert_eq!(w.see(reading(&[speakers(), buds.clone()], 1000.0)), Some(buds.id.clone()));
        assert_eq!(w.see(reading(&[speakers(), buds.clone(), tv.clone()], 1100.0)), Some(tv.id.clone()));
        assert_eq!(w.see(reading(&[speakers(), buds], 1200.0)), None);
    }

    #[test]
    fn what_was_there_at_login_or_is_no_device_is_not_new() {
        let old = Output { plugged: 50_000_000, ..out("usb", "usb", "usb") };
        let pad = Output { aside: true, ..out("pad", "usb", "headphones") };
        let digital = out("dac", "usb", "digital");
        let mut w = Watch::new(&[speakers()]);
        assert_eq!(w.see(reading(&[speakers(), old, pad, digital], 101.0)), None);
    }

    #[test]
    fn a_controllers_socket_plays_only_when_someone_picked_it() {
        let playing = |o: Output| Output { active: true, ..o };
        let ranked = |o: Output, rank| Output { rank, ..o };
        let (pad, buds) = (Output { aside: true, sink: "pad".into(), ..out("pad", "usb", "usb") }, out("bluez_card.A", "bluetooth", "buds"));
        let taken = |others: &[Output]| reading(&[others, &[playing(ranked(pad.clone(), 1109))]].concat(), 500.0);
        let went = |before: Option<&Reading>, now: &Reading, picked: bool| {
            astray(before, now, |sink| { assert_eq!(sink, "pad"); picked }).map(|o| o.id.clone())
        };
        let speakers = ranked(speakers(), 1009);
        // plugged in, and it took the sound: back to what played, even if something else ranks higher
        let dac = ranked(out("dac", "usb", "usb"), 1109);
        let before = reading(&[playing(speakers.clone()), dac.clone()], 400.0);
        assert_eq!(went(Some(&before), &taken(&[speakers.clone(), dac.clone()]), false), Some(speakers.id.clone()));
        // someone picked it: there's a headset in its socket
        assert_eq!(went(Some(&before), &taken(&[speakers.clone(), dac.clone()]), true), None);
        // the buds went, and it was the first in line; or it has been in since the start
        let before = reading(&[speakers.clone(), pad.clone(), playing(buds)], 400.0);
        assert_eq!(went(Some(&before), &taken(&[speakers.clone(), tv_off()]), false), Some(speakers.id.clone()));
        assert_eq!(went(None, &taken(&[speakers.clone(), dac.clone()]), false), Some(dac.id));
        // there's nothing else
        assert_eq!(went(None, &taken(&[tv_off()]), false), None);
        assert_eq!(went(None, &reading(&[playing(speakers), pad.clone()], 500.0), false), None);
        let mics = json!([usb(1, "a", "Yeti Stereo Microphone"), usb(2, "b", "Podcaster Mic"), usb(3, "c", "Michi Amp")]);
        assert_eq!(outputs(&mics, &json!([]), "").iter().map(|o| o.aside).collect::<Vec<_>>(), [true, true, false]);
    }

    #[test]
    fn when_the_headphones_come_out_the_tv_plays_again() {
        let (tv, phones, buds) = (tv_off(), out("pci", "pci", "headphones"), out("bluez_card.A", "bluetooth", "buds"));
        let plays = |all: &[&Output], id: &str| reading(&all.iter().map(|o| Output { active: o.id == id, ..(*o).clone() }).collect::<Vec<_>>(), 500.0);
        let speakers = speakers();
        let mut memory = Memory::default();
        let back = |memory: &Memory, before: &Reading, now: &Reading| before_that(memory, Some(before), now).map(|o| o.id.clone());
        for (all, id) in [(vec![&speakers], &speakers.id), (vec![&speakers, &buds], &buds.id), (vec![&speakers, &buds, &tv], &tv.id),
                          (vec![&speakers, &buds, &tv, &phones], &phones.id)] { memory.heard(&plays(&all, id)); }
        let before = plays(&[&speakers, &buds, &tv, &phones], &phones.id);
        // the session manager stayed on that sink, and its port is the speakers' now
        assert_eq!(back(&memory, &before, &plays(&[&speakers, &buds, &tv], &speakers.id)), Some(tv.id.clone()));
        // the TV has gone too: the buds; and when they already play, there's nothing to do
        assert_eq!(back(&memory, &before, &plays(&[&speakers, &buds], &speakers.id)), Some(buds.id.clone()));
        assert_eq!(back(&memory, &before, &plays(&[&speakers, &buds], &buds.id)), None);
        // the headphones are still in, and somebody picked the speakers
        assert_eq!(back(&memory, &before, &plays(&[&speakers, &buds, &tv, &phones], &speakers.id)), None);
        // a controller's socket had the sound for a moment: that's not what people listened to
        let pad = Output { aside: true, ..out("pad", "usb", "usb") };
        memory.heard(&plays(&[&speakers, &pad], &pad.id));
        memory.heard(&plays(&[&speakers, &pad, &buds], &buds.id));
        assert_eq!(back(&memory, &plays(&[&speakers, &pad, &buds], &buds.id), &plays(&[&speakers, &pad], &speakers.id)), None);
        // nobody knows what played before (the watch has just started)
        assert_eq!(back(&Memory::default(), &before, &plays(&[&speakers, &tv], &speakers.id)), None);
        assert!(before_that(&memory, None, &before).is_none());
    }

    #[test]
    fn a_card_listed_before_its_outputs_still_counts() {
        let buds = out("usb", "usb", "buds");
        let mut w = Watch::new(&[speakers()]);
        let mut bare = reading(&[speakers()], 500.0);
        bare.cards.push("usb".into());
        assert_eq!(w.see(bare), None);
        assert_eq!(w.see(reading(&[speakers(), buds.clone()], 501.0)), Some(buds.id));
    }

    #[test]
    fn a_jack_counts_when_something_is_really_in_it() {
        let jack = Output { sure: true, ..out("pci", "pci", "headphones") };
        let unsure = out("pci", "pci", "headphones");
        assert_eq!(Watch::new(&[speakers()]).see(reading(&[speakers(), jack.clone()], 500.0)), Some(jack.id.clone()));
        assert_eq!(Watch::new(&[speakers()]).see(reading(&[speakers(), unsure], 500.0)), None);
        assert_eq!(Watch::new(&[speakers()]).see(reading(&[speakers(), jack], 102.0)), None);
    }

    #[test]
    fn a_screen_that_wakes_up_takes_nothing() {
        let tv = Output { sure: true, ..out("pci", "pci", "tv") };
        let mut w = Watch::new(&[speakers(), tv.clone()]);
        assert_eq!(w.see(reading(&[speakers()], 500.0)), None);
        assert_eq!(w.see(reading(&[speakers(), tv.clone()], 900.0)), None);
        // unplugged for real: one screen fewer, and plugging it in again counts
        assert_eq!(w.see(Reading { screens: 0, ..reading(&[speakers()], 1000.0) }), None);
        assert_eq!(w.see(reading(&[speakers(), tv.clone()], 1100.0)), Some(tv.id));
    }

    #[test]
    fn nothing_that_comes_back_with_the_computer_is_new() {
        let buds = out("bluez_card.A", "bluetooth", "buds");
        let after = |outputs: &[Output], mono| Reading { slept: 3600.0, ..reading(outputs, mono) };
        let mut w = Watch::new(&[speakers(), buds.clone()]);
        assert_eq!(w.see(after(&[speakers()], 500.0)), None);
        assert_eq!(w.see(after(&[speakers(), buds.clone()], 505.0)), None);
        // long after waking it is a connection again
        assert_eq!(w.see(after(&[speakers()], 600.0)), None);
        assert_eq!(w.see(after(&[speakers(), buds.clone()], 700.0)), Some(buds.id));
    }

    #[test]
    fn of_several_at_once_the_one_on_your_ears() {
        let (dac, tv, set) = (out("a", "usb", "usb"), out("b", "usb", "tv"), out("c", "usb", "headset"));
        let got = Watch::new(&[speakers()]).see(reading(&[speakers(), dac, tv, set.clone()], 500.0));
        assert_eq!(got, Some(set.id));
    }

    #[test]
    fn the_pop_up_hears_why() {
        let (mut a, mut b) = (speakers(), out("bluez_card.A", "bluetooth", "buds"));
        (a.name, b.name, a.active) = ("Speakers".into(), "Buds".into(), true);
        let mut shown = Shown::default();
        let mut say = |list: &[&Output], connected: Option<&str>, ms| {
            shown.say(list, connected, false, ms).map(|l| {
                let v: Value = serde_json::from_str(&l).unwrap();
                format!("{} {} {}", v["at"], text(&v["why"]), text(&v["what"]))
            })
        };
        assert_eq!(say(&[&a], None, 1), Some("1  ".into()));
        assert_eq!(say(&[&a], None, 2), None);
        (a.active, b.active) = (false, true);
        assert_eq!(say(&[&a, &b], Some(&b.id), 3), Some("3 connected Buds".into()));
        assert_eq!(say(&[&a, &b], None, 4), None);
        (a.active, b.active) = (true, false);
        assert_eq!(say(&[&a, &b], None, 5), Some("5 switched ".into()));
        assert_eq!(say(&[&a], None, 6), Some("5 switched ".into()));
        (a.active, b.active) = (false, true);
        say(&[&a, &b], None, 7);
        a.active = true;
        assert_eq!(say(&[&a], None, 8), Some("8 gone Buds".into()));
        // what we set right ourselves is no news, unless what played is gone
        b.active = false;
        let mut shown = Shown { active: Some((b.id.clone(), b.name.clone())), line: "x".into(), ..Shown::default() };
        assert!(shown.say(&[&a, &b], None, true, 9).is_some_and(|l| l.contains("\"at\":0,\"why\":\"\"")));
        shown.active = Some((b.id.clone(), b.name.clone()));
        assert!(shown.say(&[&a], None, true, 10).is_some_and(|l| l.contains("\"at\":10,\"why\":\"gone\",\"what\":\"Buds\"")));
    }
}
