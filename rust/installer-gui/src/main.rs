//! veloguard-installer-gui — the installer's pages: language, keyboard and
//! time zone, the disk, you, your desktop and AI agents, a summary — then
//! the installation itself, step by step with a clock, done in under a
//! minute on an SSD.
//!
//! It runs as the live user and never touches a disk itself: it hands what
//! was chosen (JSON, on a pipe — it holds passwords) to
//! `veloguard-installer install --config - --events` started as root
//! (sudo on the live disc, else pkexec) and shows the events it sends back.
//! (c) VeloGuardOS — IVELINYTBG1

mod look;
mod shield;
mod timeline;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gdk, glib};
use look::{Form, Side};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const PAGES: [&str; 7] = ["Welcome", "Keyboard and time", "Disk", "You", "Desktop and AI", "Summary", "Installation"];
/// The summary's page, and the installation's
const SUMMARY: usize = 5;
const INSTALLING: usize = 6;
/// The engine's steps after the copy (kernel … finish), an equal share each
const STEPS_AFTER_COPY: f64 = 11.0;

const ENGINE_PATH: &str = "/opt/veloguard/bin/veloguard-installer";

/// The engine; VELOGUARD_INSTALLER_ENGINE points elsewhere for a test run
/// (the sudo'd command line takes the same path).
fn engine() -> String {
    std::env::var("VELOGUARD_INSTALLER_ENGINE").unwrap_or_else(|_| ENGINE_PATH.into())
}

#[derive(Clone, Default)]
struct Choice {
    locale: String,
    keymap: String,
    xkb_layout: String,
    xkb_variant: String,
    timezone: String,
    disk: String,
    filesystem: String,
    passphrase: Option<String>,
    full_name: String,
    user: String,
    password: String,
    hostname: String,
    desktop: Option<String>,
    agents: Vec<String>,
    prompt: String,
}

/// Language → (locale, console keymap, XKB layout, XKB variant, a time zone)
const LANGS: [(&str, &str, &str, &str, &str, &str); 3] = [
    ("English", "en_US.UTF-8", "us", "us", "", "UTC"),
    ("Български", "bg_BG.UTF-8", "bg_pho-utf8", "us,bg", ",phonetic", "Europe/Sofia"),
    ("日本語", "ja_JP.UTF-8", "jp106", "jp", "", "Asia/Tokyo"),
];
const KEYBOARDS: [(&str, &str, &str, &str); 6] = [
    ("English (US)", "us", "us", ""),
    ("English (US) + Bulgarian (phonetic)", "bg_pho-utf8", "us,bg", ",phonetic"),
    ("Bulgarian (BDS)", "bg_bds-utf8", "bg", "bds"),
    ("Japanese", "jp106", "jp", ""),
    ("German", "de-latin1", "de", ""),
    ("English (UK)", "uk", "gb", ""),
];
const DESKTOPS: [(&str, &str); 8] = [
    ("The disc's own (ready at once)", ""),
    ("VeloGuard Hyprland", "hyprland"),
    ("GNOME", "gnome"),
    ("COSMIC", "cosmic"),
    ("niri", "niri"),
    ("Xfce", "xfce"),
    ("i3", "i3"),
    ("No desktop (a server)", "headless"),
];
const AGENTS: [(&str, &str, bool); 5] = [
    ("Claude Code", "claude-code", true),
    ("Codex", "codex", true),
    ("Kimi Code", "kimi", true),
    ("Hermes", "hermes", false),
    ("OpenClaw", "openclaw", false),
];

/// A page: its title, what it is about and its content, scrolled if need be
struct Page {
    scroll: gtk::ScrolledWindow,
    body: gtk::Box,
    title: gtk::Label,
}

fn page(title: &str, lead: &str) -> Page {
    let body = look::boxed(gtk::Orientation::Vertical, "vg-page");
    let title = look::label(title, "vg-title");
    body.append(&title);
    if !lead.is_empty() {
        body.append(&look::label(lead, "vg-muted"));
    }
    let scroll = gtk::ScrolledWindow::builder().child(&body).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    Page { scroll, body, title }
}

fn timezones() -> Vec<String> {
    let out = Command::new("timedatectl").arg("list-timezones").output().ok();
    let mut v: Vec<String> = out
        .map(|o| String::from_utf8_lossy(&o.stdout).lines().map(|s| s.to_string()).collect())
        .unwrap_or_default();
    if v.is_empty() {
        v = ["UTC", "Europe/Sofia", "Europe/London", "Europe/Berlin", "America/New_York", "Asia/Tokyo"].map(String::from).to_vec();
    }
    v
}

#[derive(Clone)]
struct Disk {
    path: String,
    model: String,
    size: u64,
    /// why it can't be installed to
    unusable: Option<String>,
}

impl Disk {
    fn name(&self) -> &str {
        self.path.trim_start_matches("/dev/")
    }
}

fn disks() -> Vec<Disk> {
    let out = Command::new(engine()).args(["disks", "--json"]).output();
    let v: serde_json::Value = out
        .ok()
        .and_then(|o| serde_json::from_slice(&o.stdout).ok())
        .unwrap_or(serde_json::Value::Null);
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|d| Disk {
                    path: d["path"].as_str().unwrap_or("").to_string(),
                    model: d["model"].as_str().unwrap_or("").to_string(),
                    size: d["size"].as_u64().unwrap_or(0),
                    unusable: d["unusable"].as_str().map(String::from),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A disk's size as its box says it: "500 GB", "1 TB", "1.5 TB"
fn size_text(bytes: u64) -> String {
    let gb = bytes / 1_000_000_000;
    if gb < 1000 {
        return format!("{gb} GB");
    }
    let tb = format!("{:.1}", bytes as f64 / 1e12);
    format!("{} TB", tb.trim_end_matches(".0"))
}

/// One disk to pick: a radio button as wide as the list
fn disk_row(d: &Disk) -> gtk::CheckButton {
    let row = look::boxed(gtk::Orientation::Horizontal, "vg-row");
    row.set_hexpand(true);
    let name = look::label(d.name(), "vg-mono");
    name.add_css_class("vg-dname");
    name.set_wrap(false);
    row.append(&name);
    let about = d.unusable.as_deref().unwrap_or(&d.model);
    let what = look::label(about, "vg-muted");
    what.set_hexpand(true);
    // a long model is cut short; why a disk can't be used is read in full
    if d.unusable.is_none() {
        what.set_wrap(false);
        what.set_ellipsize(gtk::pango::EllipsizeMode::End);
        what.set_tooltip_text(Some(about));
    }
    row.append(&what);
    let size = look::label(&size_text(d.size), "");
    size.set_wrap(false);
    size.set_xalign(1.0);
    row.append(&size);
    let button = gtk::CheckButton::new();
    button.add_css_class("vg-disk");
    button.set_child(Some(&row));
    button.set_sensitive(d.unusable.is_none());
    button.connect_toggled(|b| look::set_class(b, "vg-picked", b.is_active()));
    button
}

fn hostname_from(name: &str) -> String {
    let base: String = name.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    format!("{}-veloguard", if base.is_empty() { "my" } else { &base[..base.len().min(20)] })
}

fn username_from(full: &str) -> String {
    let first = full.split_whitespace().next().unwrap_or("").to_lowercase();
    let u: String = first.chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit()).take(24).collect();
    if u.chars().next().is_some_and(|c| c.is_ascii_lowercase()) { u } else { String::new() }
}

fn b64(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = s.as_bytes();
    let mut o = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        o.push(T[(n >> 18) as usize & 63] as char);
        o.push(T[(n >> 12) as usize & 63] as char);
        o.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        o.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    o
}

fn config_json(c: &Choice) -> String {
    let mut v = serde_json::json!({
        "disk": c.disk, "erase_confirm": c.disk, "filesystem": c.filesystem,
        "hostname": c.hostname,
        "user": { "name": c.user, "full_name": c.full_name, "password": c.password },
        "locale": c.locale, "keymap": c.keymap, "xkb_layout": c.xkb_layout, "xkb_variant": c.xkb_variant,
        "timezone": c.timezone, "agents": c.agents,
    });
    if let Some(p) = &c.passphrase {
        v["encrypt_passphrase"] = serde_json::json!(p);
    }
    if let Some(d) = &c.desktop {
        v["desktop"] = serde_json::json!(d);
    }
    v["prompt_b64"] = serde_json::json!(if c.prompt.trim().is_empty() { "none".to_string() } else { b64(c.prompt.trim()) });
    if c.agents.is_empty() {
        v["agents"] = serde_json::json!(["none"]);
    }
    v.to_string()
}

/// The installation's overall fraction, from the engine's events
#[derive(Default)]
struct Progress {
    done: f64,
    copied: bool,
    after: u32,
}

impl Progress {
    /// Takes one event and says how far it is now; never goes back
    fn take(&mut self, e: &serde_json::Value) -> f64 {
        let copy = e["id"] == "copy";
        let at = match (e["kind"].as_str(), e["state"].as_str()) {
            (Some("step"), Some("start")) if copy => 0.06,
            (Some("progress"), _) => 0.06 + 0.66 * e["percent"].as_f64().unwrap_or(0.0).clamp(0.0, 100.0) / 100.0,
            (Some("step"), Some("done")) if copy => {
                self.copied = true;
                0.72
            }
            (Some("step"), Some("done")) if self.copied => {
                self.after += 1;
                0.72 + 0.28 * (f64::from(self.after) / STEPS_AFTER_COPY).min(1.0)
            }
            (Some("step"), Some("done")) => (self.done + 0.01).min(0.06),
            (Some("done"), _) => 1.0,
            _ => self.done,
        };
        self.done = self.done.max(at);
        self.done
    }
}

/// A note about something that went wrong
const WARNING: &str = "vg-warning";

/// A step in the list: shown once it's over, its notes under it
struct StepRow {
    id: String,
    all: gtk::Box,
    line: gtk::Box,
    tick: gtk::Label,
    name: gtk::Label,
    secs: gtk::Label,
    took: Cell<f64>,
}

impl StepRow {
    fn new(id: &str, title: &str) -> Self {
        let all = look::boxed(gtk::Orientation::Vertical, "vg-steps");
        let line = look::boxed(gtk::Orientation::Horizontal, "vg-step");
        let tick = look::label("", "vg-tick");
        tick.set_valign(gtk::Align::Start);
        let name = look::label(title, "");
        name.set_hexpand(true);
        let secs = look::label("", "vg-mono");
        secs.add_css_class("vg-muted");
        secs.set_wrap(false);
        secs.set_valign(gtk::Align::Start);
        line.append(&tick);
        line.append(&name);
        line.append(&secs);
        all.append(&line);
        all.set_visible(false);
        StepRow { id: id.into(), all, line, tick, name, secs, took: Cell::new(0.0) }
    }

    fn note(&self, text: &str, class: &str) {
        let note = look::label(text, "vg-note");
        note.add_css_class(class);
        self.all.append(&note);
    }

    /// For the finished list: `bar` between the name and the seconds; the notes
    /// for whoever points at it, only what went wrong stays in sight
    fn one_line(&self, bar: &gtk::DrawingArea, longest: bool) {
        let mut notes = vec![];
        let mut next = self.line.next_sibling();
        while let Some(note) = next {
            next = note.next_sibling();
            if !note.has_css_class(WARNING) {
                notes.extend(note.downcast_ref::<gtk::Label>().map(|l| l.text().to_string()));
                self.all.remove(&note);
            }
        }
        self.all.set_tooltip_text((!notes.is_empty()).then(|| notes.join("\n")).as_deref());
        look::set_class(&self.line, "vg-longest", longest);
        self.name.set_hexpand(false);
        self.secs.set_xalign(1.0);
        self.line.insert_child_after(bar, Some(&self.name));
    }

    fn end(&self, secs: Option<f64>) {
        match secs {
            Some(s) => {
                self.tick.set_text("✓");
                self.took.set(s);
                self.secs.set_text(&format!("{s:.1} s"));
            }
            None => {
                self.tick.set_text("✗");
                self.tick.add_css_class("vg-error");
            }
        }
        self.all.set_visible(true);
    }
}

/// The installation's page, and what it can end with
#[derive(Clone)]
struct View {
    title: gtk::Label,
    clock: gtk::Label,
    now: gtk::Label,
    /// beside the clock, at the end: what comes next
    next_up: gtk::Label,
    error: gtk::Label,
    hint: gtk::Label,
    bar: gtk::ProgressBar,
    steps: gtk::Box,
    restart: gtk::Button,
    retry: gtk::Button,
    /// the line beside the buttons: why the window didn't close
    refusal: gtk::Label,
    side: Side,
    installing: Rc<Cell<bool>>,
}

impl View {
    fn reset(&self) {
        self.title.set_text("Installing VeloGuardOS");
        self.clock.set_text("0.0");
        self.now.set_text("Starting…");
        self.now.set_visible(true);
        self.next_up.set_visible(false);
        self.error.set_visible(false);
        self.hint.set_visible(false);
        self.bar.set_fraction(0.0);
        self.bar.set_visible(true);
        look::set_class(&self.steps, "vg-finished", false);
        while let Some(row) = self.steps.first_child() {
            self.steps.remove(&row);
        }
        self.restart.set_visible(false);
        self.retry.set_visible(false);
        self.side.shield.reset();
    }

    fn over(&self) {
        self.installing.set(false);
        self.refusal.set_text("");
        look::repaint(&self.title);
    }

    fn succeeded(&self, secs: f64, rows: &[StepRow]) {
        self.over();
        self.title.set_text("VeloGuardOS is installed");
        self.clock.set_text(&format!("{secs:.1}"));
        self.now.set_visible(false);
        self.next_up.set_visible(true);
        self.bar.set_visible(false);
        timeline::show(&self.steps, rows, secs);
        self.restart.set_visible(true);
        self.restart.grab_focus();
        self.side.shield.join();
        self.side.show(INSTALLING, PAGES.len());
    }

    fn failed(&self, error: &str, hint: &str) {
        self.over();
        self.title.set_text("The installation stopped");
        self.now.set_visible(false);
        self.error.set_text(error);
        self.error.set_visible(true);
        self.hint.set_text(hint);
        self.hint.set_visible(true);
        self.retry.set_visible(true);
        self.retry.grab_focus();
        self.side.shield.jolt();
    }

    /// Starts the engine as root and follows what it reports
    fn install(&self, json: &str) {
        self.reset();
        // root through sudo (the live disc's account has it) or pkexec
        let eng = engine();
        let mut child = match Command::new("sudo")
            .args(["-n", eng.as_str(), "install", "--config", "-", "--events"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .or_else(|_| {
                Command::new("pkexec")
                    .args([eng.as_str(), "install", "--config", "-", "--events"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::null())
                    .spawn()
            }) {
            Ok(c) => c,
            Err(e) => {
                self.failed(&format!("The installer engine didn't start: {e}"), "Nothing was written to the disk.");
                return;
            }
        };
        if let Some(mut si) = child.stdin.take() {
            let _ = si.write_all(json.as_bytes());
        } // stdin closes here: the engine reads to EOF
        let (tx, rx) = mpsc::channel::<String>();
        let stdout = child.stdout.take();
        std::thread::spawn(move || {
            if let Some(o) = stdout {
                for l in BufReader::new(o).lines().map_while(Result::ok) {
                    if tx.send(l).is_err() {
                        break;
                    }
                }
            }
            let code = child.wait().map(|s| s.code().unwrap_or(1)).unwrap_or(1);
            let _ = tx.send(format!("{{\"kind\":\"exit\",\"code\":{code}}}"));
        });
        self.installing.set(true);
        self.side.shield.set_running(true);
        let view = self.clone();
        let t0 = Instant::now();
        // of this run alone: a later one has its own
        let (mut over, mut progress, mut rows) = (false, Progress::default(), Vec::<StepRow>::new());
        glib::timeout_add_local(Duration::from_millis(50), move || {
            if !over {
                view.clock.set_text(&format!("{:.1}", t0.elapsed().as_secs_f64()));
            }
            while let Ok(line) = rx.try_recv() {
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
                let kind = v["kind"].as_str().unwrap_or("");
                if !over && kind != "exit" {
                    let at = progress.take(&v);
                    view.bar.set_fraction(at);
                    view.side.shield.set_gap(shield::OPEN * (1.0 - at));
                }
                match kind {
                    "step" => {
                        let id = v["id"].as_str().unwrap_or("");
                        match v["state"].as_str() {
                            Some("start") => {
                                let title = v["title"].as_str().unwrap_or("");
                                view.now.set_text(&format!("{title}…"));
                                let row = StepRow::new(id, title);
                                view.steps.append(&row.all);
                                rows.push(row);
                            }
                            Some(state @ ("done" | "failed")) => {
                                if let Some(row) = rows.last().filter(|r| r.id == id) {
                                    row.end((state == "done").then(|| v["secs"].as_f64().unwrap_or(0.0)));
                                }
                            }
                            _ => {}
                        }
                    }
                    "note" | "warn" => {
                        if let Some(row) = rows.last() {
                            row.note(v["msg"].as_str().unwrap_or(""), if kind == "warn" { WARNING } else { "vg-muted" });
                        }
                    }
                    "done" => {
                        over = true;
                        view.succeeded(v["secs"].as_f64().unwrap_or(0.0), &rows);
                    }
                    "failed" => {
                        over = true;
                        view.failed(v["error"].as_str().unwrap_or(""), "Nothing was left mounted. The log: /var/log/veloguard-installer.log");
                    }
                    "exit" => {
                        // it ended without a word: refused as root, killed, crashed
                        if !over {
                            if let Some(row) = rows.last().filter(|r| !r.all.is_visible()) {
                                row.end(None);
                            }
                            view.failed(
                                &format!("The installation stopped unexpectedly (exit {}).", v["code"]),
                                "The disk may be half written: start again. The log: /var/log/veloguard-installer.log",
                            );
                        }
                        return glib::ControlFlow::Break;
                    }
                    _ => {}
                }
            }
            glib::ControlFlow::Continue
        });
    }
}

/// The summary's rows, label and value
fn summary_rows(grid: &gtk::Grid, rows: &[(&str, String)]) {
    while let Some(c) = grid.first_child() {
        grid.remove(&c);
    }
    for (i, (name, value)) in rows.iter().enumerate() {
        let n = look::label(name, "vg-flabel");
        n.set_xalign(1.0);
        n.set_valign(gtk::Align::Baseline);
        let v = look::label(value, "vg-mono");
        v.set_valign(gtk::Align::Baseline);
        v.set_hexpand(true);
        grid.attach(&n, 0, i as i32, 1, 1);
        grid.attach(&v, 1, i as i32, 1, 1);
    }
}

fn summary_of(c: &Choice) -> Vec<(&'static str, String)> {
    let dev = c.disk.trim_start_matches("/dev/");
    let language = LANGS.iter().find(|l| l.1 == c.locale).map_or(c.locale.as_str(), |l| l.0);
    let keyboard = KEYBOARDS.iter().find(|k| (k.1, k.3) == (c.keymap.as_str(), c.xkb_variant.as_str())).map_or(c.keymap.as_str(), |k| k.0);
    let desktop = c.desktop.as_deref().map_or("The disc's own", |id| DESKTOPS.iter().find(|d| d.1 == id).map_or(id, |d| d.0));
    let agents: Vec<&str> = AGENTS.iter().filter(|a| c.agents.iter().any(|id| id == a.1)).map(|a| a.0).collect();
    vec![
        ("Disk", format!("{dev}, {}{}", c.filesystem, if c.passphrase.is_some() { ", encrypted" } else { "" })),
        ("You", format!("{} ({})", if c.full_name.is_empty() { &c.user } else { &c.full_name }, c.user)),
        ("Computer", c.hostname.clone()),
        ("Language", language.into()),
        ("Keyboard", keyboard.into()),
        ("Time zone", c.timezone.clone()),
        ("Desktop", desktop.into()),
        ("AI agents", if agents.is_empty() { "None".into() } else { agents.join(", ") }),
    ]
}

fn main() {
    // the window belongs to install-to-disk.desktop
    glib::set_prgname(Some("install-to-disk"));
    if gtk::init().is_err() {
        eprintln!("veloguard-installer-gui: no display");
        std::process::exit(2);
    }
    glib::set_application_name("Install VeloGuardOS");
    let main_loop = glib::MainLoop::new(None, false);
    let win = gtk::Window::builder().title("Install VeloGuardOS").default_width(look::SIZE.0).default_height(look::SIZE.1).build();
    look::dress(&win);
    let installing = Rc::new(Cell::new(false));
    let choice = Rc::new(RefCell::new(Choice { filesystem: "ext4".into(), ..Default::default() }));
    let side = Side::new(&PAGES);
    let back = look::button("Back", "");
    let next = look::button("Next", "vg-primary");
    let err = look::label("", "vg-error");
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
    stack.set_vexpand(true);

    // --- welcome
    let p0 = page("Welcome to VeloGuardOS", "A security-first system based on Arch Linux, with an AI guard. Installing takes under a minute on an SSD and downloads nothing. Your AI agents and the default apps need a network: they arrive in the background after the first start.");
    let lang = look::dropdown(&LANGS.map(|l| l.0), 0);
    let form = Form::new();
    form.add("Language", &lang);
    p0.body.append(&form.grid);

    // --- keyboard & time
    let p1 = page("Keyboard and time zone", "Super+Space switches between your layouts on the desktop.");
    let kb = look::dropdown(&KEYBOARDS.map(|k| k.0), 0);
    let zones = timezones();
    let zrefs: Vec<&str> = zones.iter().map(|s| s.as_str()).collect();
    let tz = look::dropdown(&zrefs, zones.iter().position(|z| z == "UTC").unwrap_or(0) as u32);
    tz.set_enable_search(true);
    tz.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), None::<gtk::Expression>, "string")));
    let form = Form::new();
    form.add("Keyboard", &kb);
    form.add("Time zone", &tz);
    p1.body.append(&form.grid);
    {
        // a language picks its usual keyboard and time zone
        let (kb, tz, zones) = (kb.clone(), tz.clone(), zones.clone());
        lang.connect_selected_notify(move |d| {
            let (_, _, km, _, _, zone) = LANGS[d.selected() as usize];
            if let Some(i) = KEYBOARDS.iter().position(|k| k.1 == km) {
                kb.set_selected(i as u32);
            }
            if let Some(i) = zones.iter().position(|z| z == zone) {
                tz.set_selected(i as u32);
            }
        });
    }

    // --- disk
    let p2 = page("Where VeloGuardOS goes", "The whole disk you pick is erased. For dual boot or your own partitions, use “Install (advanced)” instead.");
    let found = disks();
    let dlist = look::boxed(gtk::Orientation::Vertical, "vg-stack");
    let disk_buttons: Vec<(gtk::CheckButton, Disk)> = found.iter().map(|d| (disk_row(d), d.clone())).collect();
    for (b, _) in &disk_buttons {
        if let Some((first, _)) = disk_buttons.first().filter(|(first, _)| first != b) {
            b.set_group(Some(first));
        }
        // Enter picks a row, and on the picked one goes on
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (row, next) = (b.downgrade(), next.clone());
        keys.connect_key_pressed(move |_, key, _, _| {
            let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter);
            if enter && row.upgrade().is_some_and(|r| r.is_active()) {
                next.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        b.add_controller(keys);
        dlist.append(b);
    }
    if let Some((b, _)) = disk_buttons.iter().find(|(_, d)| d.unusable.is_none()) {
        b.set_active(true);
    }
    if found.is_empty() {
        dlist.append(&look::label("No disk found that VeloGuardOS can be installed to.", "vg-error"));
    }
    p2.body.append(&dlist);
    let fs = look::dropdown(&["ext4 (simple, fast)", "btrfs (snapshots, compression)"], 0);
    let form = Form::new();
    form.add("Filesystem", &fs);
    p2.body.append(&form.grid);
    let enc = look::check("Encrypt the disk (asked for at every start)");
    p2.body.append(&enc);
    let pass1 = look::password("8 characters or more");
    let pass2 = look::password("");
    let form = Form::new();
    form.add("Passphrase", &pass1);
    form.add("Passphrase again", &pass2);
    form.grid.set_visible(false);
    p2.body.append(&form.grid);
    {
        let grid = form.grid.clone();
        enc.connect_toggled(move |c| grid.set_visible(c.is_active()));
    }

    // --- you
    let p3 = page("About you", "");
    let full = look::entry();
    let user = look::entry();
    let pw1 = look::password("4 characters or more");
    let pw2 = look::password("");
    let host = look::entry();
    {
        let (user, host) = (user.clone(), host.clone());
        full.connect_changed(move |e| {
            let t = e.text();
            user.set_text(&username_from(&t));
            host.set_text(&hostname_from(&t));
        });
    }
    let form = Form::new();
    form.add("Your name", &full);
    form.add("User name", &user);
    form.add("Password", &pw1);
    form.add("Password again", &pw2);
    form.add("Computer name", &host);
    p3.body.append(&form.grid);
    p3.body.append(&look::label("Your password is also the administrator's (sudo); the root account stays locked.", "vg-muted"));

    // what was wrong with an answer is taken back as soon as one changes
    for field in [&full, &user, &host].map(|e| e.upcast_ref::<gtk::Editable>()).into_iter()
        .chain([&pw1, &pw2, &pass1, &pass2].map(|e| e.upcast_ref())) {
        let err = err.clone();
        field.connect_changed(move |_| err.set_text(""));
    }

    // --- desktop & AI
    let p4 = page("Your desktop and AI agents", "A desktop other than the disc's is installed on the first start with a network; until then you have the disc's.");
    let de = look::dropdown(&DESKTOPS.map(|d| d.0), 0);
    let agents = gtk::Grid::new();
    agents.add_css_class("vg-form");
    let agent_boxes: Vec<(gtk::CheckButton, &str)> = AGENTS
        .iter()
        .enumerate()
        .map(|(i, (n, id, on))| {
            let c = look::check(n);
            c.set_active(*on);
            agents.attach(&c, i as i32 % 2, i as i32 / 2, 1, 1);
            (c, *id)
        })
        .collect();
    let chosen = look::boxed(gtk::Orientation::Vertical, "vg-stack");
    chosen.append(&agents);
    let hint = |text| {
        let l = look::label(text, "vg-muted");
        l.add_css_class("vg-hint");
        l
    };
    chosen.append(&hint("Installed in the background after the first start."));
    let prompt = gtk::TextView::new();
    prompt.set_wrap_mode(gtk::WrapMode::WordChar);
    prompt.set_accepts_tab(false);
    {
        // Enter goes on (Shift+Enter: a new line); Up and Down leave the text
        // from its first and last line
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (view, next, win) = (prompt.downgrade(), next.clone(), win.downgrade());
        keys.connect_key_pressed(move |_, key, _, mods| {
            let (Some(view), Some(win)) = (view.upgrade(), win.upgrade()) else { return glib::Propagation::Proceed };
            let mut at = view.buffer().iter_at_mark(&view.buffer().get_insert());
            match key {
                gdk::Key::Return | gdk::Key::KP_Enter if !mods.contains(gdk::ModifierType::SHIFT_MASK) => next.emit_clicked(),
                gdk::Key::Up if !view.backward_display_line(&mut at) => {
                    win.child_focus(gtk::DirectionType::Up);
                }
                gdk::Key::Down if !view.forward_display_line(&mut at) => {
                    win.child_focus(gtk::DirectionType::Down);
                }
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        prompt.add_controller(keys);
    }
    let textbox = look::boxed(gtk::Orientation::Vertical, "vg-textbox");
    textbox.append(&gtk::ScrolledWindow::builder().child(&prompt).vexpand(true).build());
    // as high as the CSS says, not all that is left of the page
    textbox.set_vexpand(false);
    let written = look::boxed(gtk::Orientation::Vertical, "vg-stack");
    written.append(&textbox);
    written.append(&hint("Standing instructions for your agent (optional)."));
    let form = Form::new();
    form.add("Desktop", &de);
    let (l, _) = form.add("AI agents", &chosen);
    l.add_css_class("vg-top");
    l.set_valign(gtk::Align::Start);
    l.set_mnemonic_widget(agent_boxes.first().map(|(c, _)| c));
    let (l, _) = form.add("Instructions", &written);
    l.add_css_class("vg-top");
    l.set_valign(gtk::Align::Start);
    l.set_mnemonic_widget(Some(&prompt));
    p4.body.append(&form.grid);

    // --- summary
    let p5 = page("Ready to install", "");
    let summary = gtk::Grid::new();
    summary.add_css_class("vg-form");
    p5.body.append(&summary);
    let warn = look::label("", "vg-error");
    p5.body.append(&warn);

    // --- installing
    let p6 = page("Installing VeloGuardOS", "");
    let time = look::boxed(gtk::Orientation::Horizontal, "vg-time");
    let clock = look::label("0.0", "vg-clock");
    let unit = look::label(" s", "vg-unit");
    for l in [&clock, &unit] {
        l.set_wrap(false);
        l.set_valign(gtk::Align::Baseline);
        time.append(l);
    }
    let next_up = look::label("Remove the disc and restart. Your AI agents and the default apps arrive in the background after the first start with a network.", "vg-next");
    next_up.set_hexpand(true);
    next_up.set_valign(gtk::Align::Center);
    next_up.set_visible(false);
    time.append(&next_up);
    p6.body.append(&time);
    let now = look::label("", "");
    p6.body.append(&now);
    for text in [&now, &err] {
        text.connect_label_notify(look::repaint);
    }
    let error = look::label("", "vg-error");
    p6.body.append(&error);
    let where_log = look::label("", "vg-muted");
    p6.body.append(&where_log);
    let bar = gtk::ProgressBar::new();
    bar.add_css_class("vg-line");
    p6.body.append(&bar);
    let steps = look::boxed(gtk::Orientation::Vertical, "vg-steps");
    steps.add_css_class("vg-list");
    let log = gtk::ScrolledWindow::builder().child(&steps).hscrollbar_policy(gtk::PolicyType::Never).vexpand(true).build();
    log.add_css_class("vg-log");
    // the newest step stays in sight, at the end the first: once the list has
    // grown, not while GTK is still laying it out
    let list = steps.clone();
    log.vadjustment().connect_changed(move |a| {
        let (a, list) = (a.clone(), list.clone());
        glib::idle_add_local_once(move || {
            let hidden = a.upper() - a.page_size();
            // room for the scrollbar beside the seconds
            look::set_class(&list, "vg-scrolls", hidden > 0.5);
            a.set_value(if list.has_css_class("vg-finished") { 0.0 } else { hidden });
        });
    });
    p6.body.append(&log);
    let restart = look::button("Restart now", "vg-primary");
    restart.connect_clicked(|_| {
        let _ = Command::new("systemctl").arg("reboot").status();
    });
    let retry = look::button("Try again", "vg-primary");
    let view = View {
        title: p6.title.clone(),
        clock,
        now,
        next_up,
        error,
        hint: where_log,
        bar,
        steps,
        restart: restart.clone(),
        retry: retry.clone(),
        refusal: err.clone(),
        side: side.clone(),
        installing: installing.clone(),
    };
    view.restart.set_visible(false);
    view.retry.set_visible(false);

    for (i, p) in [&p0, &p1, &p2, &p3, &p4, &p5, &p6].into_iter().enumerate() {
        stack.add_named(&p.scroll, Some(&i.to_string()));
    }

    // --- navigation
    let nav = look::boxed(gtk::Orientation::Horizontal, "vg-nav");
    err.set_hexpand(true);
    nav.append(&err);
    for b in [&back, &next, &retry, &restart] {
        b.set_valign(gtk::Align::Center);
        nav.append(b);
    }
    let at = Rc::new(Cell::new(0usize));
    // how many pages have been answered: that many nodes are lit
    let answered = Rc::new(Cell::new(0usize));
    let show: Rc<dyn Fn(usize)> = {
        let (stack, side, back, next, err, at, answered) =
            (stack.clone(), side.clone(), back.clone(), next.clone(), err.clone(), at.clone(), answered.clone());
        let disk_buttons = disk_buttons.clone();
        let (lang, kb, fs, full, de) = (lang.clone(), kb.clone(), fs.clone(), full.clone(), de.clone());
        Rc::new(move |i: usize| {
            at.set(i);
            err.set_text("");
            stack.set_visible_child_name(&i.to_string());
            side.show(i, answered.get());
            back.set_visible(i > 0 && i < INSTALLING);
            next.set_visible(i < INSTALLING);
            next.set_label(if i == SUMMARY { "Erase and install" } else { "Next" });
            look::set_class(&next, "vg-primary", i != SUMMARY);
            look::set_class(&next, "vg-erase", i == SUMMARY);
            // the page's first control; on the summary Back, so that one Enter
            // too many erases nothing
            let first: Option<gtk::Widget> = match i {
                0 => Some(lang.clone().upcast()),
                1 => Some(kb.clone().upcast()),
                2 => Some(disk_buttons.iter().find(|(b, _)| b.is_active()).map_or(fs.clone().upcast(), |(b, _)| b.clone().upcast())),
                3 => Some(full.clone().upcast()),
                4 => Some(de.clone().upcast()),
                SUMMARY => Some(back.clone().upcast()),
                _ => None,
            };
            if let Some(w) = first {
                w.grab_focus();
            }
        })
    };
    {
        let (show, at) = (show.clone(), at.clone());
        back.connect_clicked(move |_| show(at.get().saturating_sub(1)));
    }
    {
        let (show, view, side, answered) = (show.clone(), view.clone(), side.clone(), answered.clone());
        retry.connect_clicked(move |_| {
            view.reset();
            answered.set(SUMMARY);
            side.shield.set_lit(SUMMARY);
            show(SUMMARY);
        });
    }
    {
        // Escape, and a TV remote's Back
        let keys = gtk::EventControllerKey::new();
        let back = back.clone();
        keys.connect_key_pressed(move |_, key, _, _| {
            if matches!(key, gdk::Key::Escape | gdk::Key::Back) && back.is_visible() {
                back.emit_clicked();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        win.add_controller(keys);
    }

    // collecting and checking each page
    let gather = {
        let (choice, lang, kb, tz, zones) = (choice.clone(), lang.clone(), kb.clone(), tz.clone(), zones.clone());
        let (disk_buttons, fs, enc, pass1, pass2) = (disk_buttons.clone(), fs.clone(), enc.clone(), pass1.clone(), pass2.clone());
        let (full, user, pw1, pw2, host, de, prompt) = (full.clone(), user.clone(), pw1.clone(), pw2.clone(), host.clone(), de.clone(), prompt.clone());
        let agent_ids: Vec<(gtk::CheckButton, String)> = agent_boxes.iter().map(|(c, id)| (c.clone(), id.to_string())).collect();
        move |page: usize| -> Result<(), String> {
            let mut c = choice.borrow_mut();
            match page {
                0 => {
                    c.locale = LANGS[lang.selected() as usize].1.into();
                }
                1 => {
                    let k = KEYBOARDS[kb.selected() as usize];
                    c.keymap = k.1.into();
                    c.xkb_layout = k.2.into();
                    c.xkb_variant = k.3.into();
                    c.timezone = zones.get(tz.selected() as usize).cloned().unwrap_or_else(|| "UTC".into());
                }
                2 => {
                    c.disk = disk_buttons.iter().find(|(b, _)| b.is_active() && b.is_sensitive()).map(|(_, d)| d.path.clone())
                        .ok_or("Pick a disk")?;
                    c.filesystem = if fs.selected() == 1 { "btrfs".into() } else { "ext4".into() };
                    c.passphrase = None;
                    if enc.is_active() {
                        let (a, b) = (pass1.text().to_string(), pass2.text().to_string());
                        if a.len() < 8 {
                            return Err("The encryption passphrase needs 8 characters or more".into());
                        }
                        if a != b {
                            return Err("The two passphrases differ".into());
                        }
                        c.passphrase = Some(a);
                    }
                }
                3 => {
                    c.full_name = full.text().trim().to_string();
                    c.user = user.text().trim().to_string();
                    c.hostname = host.text().trim().to_string();
                    let (a, b) = (pw1.text().to_string(), pw2.text().to_string());
                    if c.user.is_empty() || !c.user.chars().all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '_' || x == '-')
                        || !c.user.chars().next().is_some_and(|x| x.is_ascii_lowercase())
                    {
                        return Err("The user name: lowercase letters and digits, starting with a letter".into());
                    }
                    if c.full_name.contains([':', ',']) {
                        return Err("Your name can't contain ':' or ','".into());
                    }
                    if a.len() < 4 || a.contains(':') {
                        return Err("The password needs 4 characters or more (no ':')".into());
                    }
                    if a != b {
                        return Err("The two passwords differ".into());
                    }
                    if c.hostname.is_empty() || !c.hostname.chars().all(|x| x.is_ascii_alphanumeric() || x == '-') {
                        return Err("The computer name: letters, digits and '-'".into());
                    }
                    c.password = a;
                }
                4 => {
                    let id = DESKTOPS[de.selected() as usize].1;
                    c.desktop = if id.is_empty() { None } else { Some(id.into()) };
                    c.agents = agent_ids.iter().filter(|(b, _)| b.is_active()).map(|(_, id)| id.clone()).collect();
                    let buf = prompt.buffer();
                    c.prompt = buf.text(&buf.start_iter(), &buf.end_iter(), false).to_string();
                }
                _ => {}
            }
            Ok(())
        }
    };

    // Half an installation is no system: the window stays until it's over
    // (Super+Q, a title bar's X, the Home button of a TV's remote).
    {
        let (ml, installing, err) = (main_loop.clone(), installing.clone(), err.clone());
        win.connect_close_request(move |_| {
            if installing.get() {
                err.set_text("Still installing: this window can be closed when it's done.");
                let err = err.clone();
                glib::timeout_add_seconds_local_once(8, move || err.set_text(""));
                return glib::Propagation::Stop;
            }
            ml.quit();
            glib::Propagation::Proceed
        });
    }

    {
        let (show, at, answered, side, err, choice) = (show.clone(), at.clone(), answered.clone(), side.clone(), err.clone(), choice.clone());
        let disk_buttons = disk_buttons.clone();
        next.connect_clicked(move |_| {
            let i = at.get();
            if i >= INSTALLING {
                return;
            }
            if let Err(e) = gather(i) {
                err.set_text(&e);
                return;
            }
            answered.set(answered.get().max(i + 1));
            if i + 1 == SUMMARY {
                let c = choice.borrow();
                summary_rows(&summary, &summary_of(&c));
                if let Some((_, d)) = disk_buttons.iter().find(|(_, d)| d.path == c.disk) {
                    let model = if d.model.is_empty() { String::new() } else { format!("{}, ", d.model) };
                    warn.set_text(&format!("Everything on {} ({model}{}) will be erased.", d.name(), size_text(d.size)));
                }
            }
            show(i + 1);
            if i == SUMMARY {
                side.shield.set_lit(answered.get());
                let json = config_json(&choice.borrow());
                view.install(&json);
            }
        });
    }

    let column = gtk::Box::new(gtk::Orientation::Vertical, 0);
    column.append(&stack);
    column.append(&nav);
    let right = look::clamp(&column, 42.0, true);
    right.set_hexpand(true);
    right.set_vexpand(true);
    let padded = look::boxed(gtk::Orientation::Horizontal, "vg-right");
    padded.append(&right);
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.append(&side.panel);
    root.append(&padded);
    // never a minimum size of its own: a window made small at once (out of full
    // screen) takes that size, and the text follows it down
    let fit = gtk::ScrolledWindow::builder().child(&root).hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::External).build();
    win.set_child(Some(&fit));
    win.set_default_widget(Some(&next));
    win.set_focus_visible(true);
    win.present();
    show(0);
    main_loop.run();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_from_a_full_name() {
        assert_eq!(username_from("Ada Lovelace"), "ada");
        assert_eq!(username_from("Ádam"), "dam");
        assert_eq!(hostname_from("Ada Lovelace"), "adalovelace-veloguard");
        assert_eq!(hostname_from(""), "my-veloguard");
    }

    #[test]
    fn base64_matches_the_standard() {
        assert_eq!(b64("hi"), "aGk=");
        assert_eq!(b64("abc"), "YWJj");
        assert_eq!(b64("guard!"), "Z3VhcmQh");
    }

    #[test]
    fn the_json_carries_the_disk_twice_and_no_empty_agents() {
        let c = Choice { disk: "/dev/vda".into(), user: "iv".into(), password: "pw12".into(), hostname: "h".into(), ..Default::default() };
        let v: serde_json::Value = serde_json::from_str(&config_json(&c)).unwrap();
        assert_eq!(v["erase_confirm"], "/dev/vda");
        assert_eq!(v["agents"], serde_json::json!(["none"]));
        assert_eq!(v["prompt_b64"], "none");
        assert!(v.get("encrypt_passphrase").is_none());
    }

    #[test]
    fn disk_sizes_read_like_the_box() {
        assert_eq!(size_text(500_107_862_016), "500 GB");
        assert_eq!(size_text(1_000_204_886_016), "1 TB");
        assert_eq!(size_text(1_500_301_910_016), "1.5 TB");
    }

    #[test]
    fn progress_follows_the_steps_and_never_goes_back() {
        let mut p = Progress::default();
        let mut take = |e: serde_json::Value| p.take(&e);
        for _ in 0..7 {
            assert!(take(serde_json::json!({ "kind": "step", "state": "done", "id": "plan" })) <= 0.06);
        }
        let half = take(serde_json::json!({ "kind": "progress", "id": "copy", "percent": 50 }));
        assert!((half - 0.39).abs() < 1e-9);
        assert_eq!(take(serde_json::json!({ "kind": "progress", "id": "copy", "percent": 10 })), half);
        assert_eq!(take(serde_json::json!({ "kind": "step", "state": "done", "id": "copy" })), 0.72);
        for _ in 0..10 {
            assert!(take(serde_json::json!({ "kind": "step", "state": "done", "id": "kernel" })) < 1.0);
        }
        assert_eq!(take(serde_json::json!({ "kind": "done" })), 1.0);
    }
}
