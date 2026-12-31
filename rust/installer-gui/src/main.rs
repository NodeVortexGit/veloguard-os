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

use gtk4 as gtk;
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Duration, Instant};

const ENGINE_PATH: &str = "/opt/veloguard/bin/veloguard-installer";

/// The engine; VELOGUARD_INSTALLER_ENGINE points elsewhere for a test run
/// (the sudo'd command line takes the same path).
fn engine() -> String {
    std::env::var("VELOGUARD_INSTALLER_ENGINE").unwrap_or_else(|_| ENGINE_PATH.into())
}

const CSS: &str = r#"
window { background: #0b1324; color: #e6f1ff; }
.side { background: #101c33; padding: 24px 18px; }
.side label.step { color: #6f86a8; padding: 4px 0; }
.side label.step.now { color: #33ccff; font-weight: bold; }
.side label.step.past { color: #9fb6d6; }
.title { font-size: 26px; font-weight: 800; color: #ffffff; }
.lead { color: #9fb6d6; }
.card { background: #13203a; border-radius: 14px; padding: 16px; }
.danger { color: #ff8a8a; font-weight: bold; }
.ok { color: #6ee7b7; }
.big { font-size: 40px; font-weight: 800; color: #33ccff; }
button.suggested-action { background: #33ccff; color: #08111f; font-weight: bold; border-radius: 10px; padding: 8px 22px; }
button.destructive-action { background: #ff5c5c; color: #1a0606; font-weight: bold; border-radius: 10px; padding: 8px 22px; }
progressbar trough { min-height: 10px; border-radius: 6px; background: #1c2b4a; }
progressbar progress { min-height: 10px; border-radius: 6px; background: #33ccff; }
entry, dropdown, textview { border-radius: 8px; }
"#;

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
    ("the disc's own (ready at once)", ""),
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

fn label(text: &str, class: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(text));
    l.set_xalign(0.0);
    l.set_wrap(true);
    if !class.is_empty() {
        l.add_css_class(class);
    }
    l
}

fn page(title: &str, lead: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 14);
    b.set_margin_top(36);
    b.set_margin_bottom(24);
    b.set_margin_start(40);
    b.set_margin_end(40);
    b.append(&label(title, "title"));
    if !lead.is_empty() {
        b.append(&label(lead, "lead"));
    }
    b
}

fn dropdown(items: &[&str], selected: u32) -> gtk::DropDown {
    let d = gtk::DropDown::from_strings(items);
    d.set_selected(selected);
    d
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

struct DiskRow {
    path: String,
    text: String,
    usable: bool,
}

fn disks() -> Vec<DiskRow> {
    let out = Command::new(engine()).args(["disks", "--json"]).output();
    let v: serde_json::Value = out
        .ok()
        .and_then(|o| serde_json::from_slice(&o.stdout).ok())
        .unwrap_or(serde_json::Value::Null);
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|d| {
                    let path = d["path"].as_str().unwrap_or("").to_string();
                    let gb = d["size"].as_u64().unwrap_or(0) / 1_000_000_000;
                    let model = d["model"].as_str().unwrap_or("");
                    let why = d["unusable"].as_str();
                    DiskRow {
                        text: format!("{path} — {gb} GB {model}{}", why.map(|w| format!("  ({w})")).unwrap_or_default()),
                        usable: why.is_none(),
                        path,
                    }
                })
                .collect()
        })
        .unwrap_or_default()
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

fn main() {
    if gtk::init().is_err() {
        eprintln!("veloguard-installer-gui: no display");
        std::process::exit(2);
    }
    let css = gtk::CssProvider::new();
    css.load_from_string(CSS);
    if let Some(d) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
    let main_loop = glib::MainLoop::new(None, false);
    let win = gtk::Window::builder().title("Install VeloGuardOS").default_width(980).default_height(640).build();
    let installing = Rc::new(Cell::new(false));
    let choice = Rc::new(RefCell::new(Choice { filesystem: "ext4".into(), ..Default::default() }));

    // the sidebar: where you are
    let names = ["Welcome", "Keyboard & time", "Disk", "You", "Desktop & AI", "Summary", "Installing"];
    let side = gtk::Box::new(gtk::Orientation::Vertical, 2);
    side.add_css_class("side");
    side.set_size_request(210, -1);
    let logo = label("VeloGuardOS", "title");
    logo.set_margin_bottom(18);
    side.append(&logo);
    let marks: Vec<gtk::Label> = names.iter().map(|n| { let l = label(n, "step"); side.append(&l); l }).collect();
    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::SlideLeft);
    stack.set_hexpand(true);
    stack.set_vexpand(true);

    // --- 0 welcome
    let p0 = page("Welcome to VeloGuardOS", "A security-first Arch-based system with an AI guard. The installation takes under a minute on an SSD and downloads nothing — what needs a network (your AI agents, the default apps) arrives in the background after the first start.");
    let lang = dropdown(&LANGS.map(|l| l.0), 0);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    row.append(&label("Language", ""));
    row.append(&lang);
    p0.append(&row);

    // --- 1 keyboard & time
    let p1 = page("Keyboard and time zone", "Super+Space switches between your layouts on the desktop.");
    let kb = dropdown(&KEYBOARDS.map(|k| k.0), 0);
    let zones = timezones();
    let zrefs: Vec<&str> = zones.iter().map(|s| s.as_str()).collect();
    let tz = dropdown(&zrefs, zones.iter().position(|z| z == "UTC").unwrap_or(0) as u32);
    tz.set_enable_search(true);
    tz.set_expression(Some(gtk::PropertyExpression::new(gtk::StringObject::static_type(), None::<gtk::Expression>, "string")));
    for (t, w) in [("Keyboard", kb.clone().upcast::<gtk::Widget>()), ("Time zone", tz.clone().upcast())] {
        let r = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let l = label(t, "");
        l.set_width_chars(12);
        r.append(&l);
        r.append(&w);
        p1.append(&r);
    }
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

    // --- 2 disk
    let p2 = page("Where VeloGuardOS goes", "The whole disk you pick is erased. For dual boot or your own partitions, use “Install (advanced)” instead.");
    let rows = disks();
    let dlist = gtk::ListBox::new();
    dlist.add_css_class("card");
    let mut first: Option<gtk::CheckButton> = None;
    let disk_buttons: Rc<RefCell<Vec<(gtk::CheckButton, String)>>> = Rc::new(RefCell::new(vec![]));
    for d in &rows {
        let cb = gtk::CheckButton::with_label(&d.text);
        cb.set_sensitive(d.usable);
        if let Some(f) = &first {
            cb.set_group(Some(f));
        } else {
            first = Some(cb.clone());
        }
        if d.usable && !disk_buttons.borrow().iter().any(|(b, _)| b.is_active()) {
            cb.set_active(true);
        }
        disk_buttons.borrow_mut().push((cb.clone(), d.path.clone()));
        dlist.append(&cb);
    }
    if rows.is_empty() {
        dlist.append(&label("No disk found that VeloGuardOS can be installed to.", "danger"));
    }
    p2.append(&dlist);
    let fs = dropdown(&["ext4 (simple, fast)", "btrfs (snapshots, compression)"], 0);
    let enc = gtk::CheckButton::with_label("Encrypt the disk (asked for at every start)");
    let pass1 = gtk::PasswordEntry::new();
    pass1.set_show_peek_icon(true);
    pass1.set_property("placeholder-text", "encryption passphrase (8+ characters)");
    let pass2 = gtk::PasswordEntry::new();
    pass2.set_property("placeholder-text", "the same again");
    pass1.set_sensitive(false);
    pass2.set_sensitive(false);
    {
        let (p1e, p2e) = (pass1.clone(), pass2.clone());
        enc.connect_toggled(move |c| {
            p1e.set_sensitive(c.is_active());
            p2e.set_sensitive(c.is_active());
        });
    }
    let r = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    r.append(&label("Filesystem", ""));
    r.append(&fs);
    p2.append(&r);
    p2.append(&enc);
    p2.append(&pass1);
    p2.append(&pass2);

    // --- 3 you
    let p3 = page("About you", "");
    let full = gtk::Entry::builder().placeholder_text("Your name").build();
    let user = gtk::Entry::builder().placeholder_text("user name (lowercase)").build();
    let pw1 = gtk::PasswordEntry::new();
    pw1.set_show_peek_icon(true);
    pw1.set_property("placeholder-text", "password");
    let pw2 = gtk::PasswordEntry::new();
    pw2.set_property("placeholder-text", "the same again");
    let host = gtk::Entry::builder().placeholder_text("computer name").build();
    {
        let (user, host) = (user.clone(), host.clone());
        full.connect_changed(move |e| {
            let t = e.text();
            user.set_text(&username_from(&t));
            host.set_text(&hostname_from(&t));
        });
    }
    for w in [full.clone().upcast::<gtk::Widget>(), user.clone().upcast(), pw1.clone().upcast(), pw2.clone().upcast(), host.clone().upcast()] {
        p3.append(&w);
    }
    p3.append(&label("Your password is also the administrator's (sudo); the root account stays locked.", "lead"));

    // --- 4 desktop & AI
    let p4 = page("Your desktop and AI agents", "A desktop other than the disc's is installed on the first start with a network; until then you have the disc's.");
    let de = dropdown(&DESKTOPS.map(|d| d.0), 0);
    p4.append(&de);
    p4.append(&label("AI agents (installed in the background after the first start):", ""));
    let agent_boxes: Vec<(gtk::CheckButton, &str)> = AGENTS
        .iter()
        .map(|(n, id, on)| {
            let c = gtk::CheckButton::with_label(n);
            c.set_active(*on);
            p4.append(&c);
            (c, *id)
        })
        .collect();
    p4.append(&label("Standing instructions for your agent (optional):", ""));
    let prompt = gtk::TextView::new();
    prompt.set_wrap_mode(gtk::WrapMode::WordChar);
    let sw = gtk::ScrolledWindow::builder().child(&prompt).min_content_height(90).build();
    sw.add_css_class("card");
    p4.append(&sw);

    // --- 5 summary
    let p5 = page("Ready to install", "");
    let summary = label("", "");
    summary.add_css_class("card");
    p5.append(&summary);
    let warn = label("", "danger");
    p5.append(&warn);

    // --- 6 installing
    let p6 = page("Installing VeloGuardOS", "");
    let clock = label("0.0 s", "big");
    p6.append(&clock);
    let now = label("Starting…", "lead");
    p6.append(&now);
    let bar = gtk::ProgressBar::new();
    p6.append(&bar);
    let steps_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
    steps_box.add_css_class("card");
    p6.append(&steps_box);
    let restart = gtk::Button::with_label("Restart now");
    restart.add_css_class("suggested-action");
    restart.set_visible(false);
    restart.set_halign(gtk::Align::End);
    p6.append(&restart);
    restart.connect_clicked(|_| {
        let _ = Command::new("systemctl").arg("reboot").status();
    });

    let pages = [&p0, &p1, &p2, &p3, &p4, &p5, &p6];
    for (i, p) in pages.iter().enumerate() {
        stack.add_named(*p, Some(&i.to_string()));
    }

    // navigation
    let back = gtk::Button::with_label("Back");
    let next = gtk::Button::with_label("Next");
    next.add_css_class("suggested-action");
    let err = label("", "danger");
    let nav = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    nav.set_margin_start(40);
    nav.set_margin_end(40);
    nav.set_margin_bottom(20);
    err.set_hexpand(true);
    nav.append(&err);
    nav.append(&back);
    nav.append(&next);
    let at = Rc::new(RefCell::new(0usize));
    let show: Rc<dyn Fn(usize)> = {
        let (stack, marks, back, next, at) = (stack.clone(), marks.clone(), back.clone(), next.clone(), at.clone());
        Rc::new(move |i: usize| {
            *at.borrow_mut() = i;
            stack.set_visible_child_name(&i.to_string());
            for (j, m) in marks.iter().enumerate() {
                m.remove_css_class("now");
                m.remove_css_class("past");
                if j == i {
                    m.add_css_class("now");
                } else if j < i {
                    m.add_css_class("past");
                }
            }
            back.set_visible(i > 0 && i < 6);
            next.set_visible(i < 6);
            next.set_label(if i == 5 { "Erase and install" } else { "Next" });
            if i == 5 {
                next.remove_css_class("suggested-action");
                next.add_css_class("destructive-action");
            } else {
                next.remove_css_class("destructive-action");
                next.add_css_class("suggested-action");
            }
        })
    };
    show(0);
    {
        let (show, at, err) = (show.clone(), at.clone(), err.clone());
        back.connect_clicked(move |_| {
            err.set_text("");
            let i = *at.borrow();
            show(i.saturating_sub(1));
        });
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
                    c.disk = disk_buttons.borrow().iter().find(|(b, _)| b.is_active() && b.is_sensitive()).map(|(_, p)| p.clone())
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
                return glib::Propagation::Stop;
            }
            ml.quit();
            glib::Propagation::Proceed
        });
    }

    let start_install = {
        let (choice, clock, now, bar, steps_box, restart, err, installing) =
            (choice.clone(), clock.clone(), now.clone(), bar.clone(), steps_box.clone(), restart.clone(), err.clone(), installing.clone());
        move || {
            let json = config_json(&choice.borrow());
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
                    err.set_text(&format!("The installer engine didn't start: {e}"));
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
            let t0 = Instant::now();
            let rows: Rc<RefCell<Vec<(String, gtk::Label)>>> = Rc::new(RefCell::new(vec![]));
            installing.set(true);
            let (clock, now, bar, steps_box, restart, err, installing) =
                (clock.clone(), now.clone(), bar.clone(), steps_box.clone(), restart.clone(), err.clone(), installing.clone());
            glib::timeout_add_local(Duration::from_millis(50), move || {
                if installing.get() {
                    clock.set_text(&format!("{:.1} s", t0.elapsed().as_secs_f64()));
                }
                while let Ok(line) = rx.try_recv() {
                    let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
                    match v["kind"].as_str().unwrap_or("") {
                        "step" => {
                            let id = v["id"].as_str().unwrap_or("").to_string();
                            let title = v["title"].as_str().unwrap_or("").to_string();
                            match v["state"].as_str() {
                                Some("start") => {
                                    now.set_text(&format!("{title}…"));
                                    let l = label(&format!("○  {title}"), "lead");
                                    steps_box.append(&l);
                                    rows.borrow_mut().push((id, l));
                                    if v["id"] != "copy" {
                                        bar.pulse();
                                    }
                                }
                                Some("done") => {
                                    if let Some((_, l)) = rows.borrow().iter().find(|(i, _)| *i == id) {
                                        l.set_text(&format!("✓  {title}  ({:.1} s)", v["secs"].as_f64().unwrap_or(0.0)));
                                        l.remove_css_class("lead");
                                        l.add_css_class("ok");
                                    }
                                }
                                Some("failed") => {
                                    if let Some((_, l)) = rows.borrow().iter().find(|(i, _)| *i == id) {
                                        l.set_text(&format!("✗  {title}: {}", v["error"].as_str().unwrap_or("")));
                                        l.add_css_class("danger");
                                    }
                                }
                                _ => {}
                            }
                        }
                        "progress" => {
                            bar.set_fraction(v["percent"].as_f64().unwrap_or(0.0) / 100.0);
                        }
                        "note" => {
                            let l = label(&format!("    {}", v["msg"].as_str().unwrap_or("")), "lead");
                            steps_box.append(&l);
                        }
                        "done" => {
                            installing.set(false);
                            err.set_text("");
                            clock.set_text(&format!("{:.1} s", v["secs"].as_f64().unwrap_or(0.0)));
                            now.set_text("VeloGuardOS is installed. Remove the disc and restart. Your AI agents and the default apps arrive in the background after the first start with a network.");
                            bar.set_fraction(1.0);
                            restart.set_visible(true);
                        }
                        "failed" => {
                            installing.set(false);
                            err.set_text("");
                            now.set_text(&format!("The installation stopped: {}\nNothing was left mounted. The log: /var/log/veloguard-installer.log", v["error"].as_str().unwrap_or("")));
                            now.add_css_class("danger");
                        }
                        "exit" => {
                            // it ended without a word: refused as root, killed, crashed
                            if installing.replace(false) {
                                err.set_text("");
                                now.set_text(&format!("The installation stopped unexpectedly (exit {}). The disk may be half written: start again. The log: /var/log/veloguard-installer.log", v["code"]));
                                now.add_css_class("danger");
                            }
                            return glib::ControlFlow::Break;
                        }
                        _ => {}
                    }
                }
                glib::ControlFlow::Continue
            });
        }
    };

    {
        let (show, at, err, summary, warn, choice) = (show.clone(), at.clone(), err.clone(), summary.clone(), warn.clone(), choice.clone());
        let start_install = Rc::new(start_install);
        next.connect_clicked(move |_| {
            let i = *at.borrow();
            if let Err(e) = gather(i) {
                err.set_text(&e);
                return;
            }
            err.set_text("");
            if i == 4 {
                let c = choice.borrow();
                summary.set_text(&format!(
                    "Disk:            {} ({}{})\nYou:             {} ({})\nComputer:        {}\nLanguage:        {}\nKeyboard:        {}{}\nTime zone:       {}\nDesktop:         {}\nAI agents:       {}",
                    c.disk, c.filesystem, if c.passphrase.is_some() { ", encrypted" } else { "" },
                    if c.full_name.is_empty() { &c.user } else { &c.full_name }, c.user, c.hostname, c.locale,
                    c.xkb_layout, if c.xkb_variant.is_empty() { String::new() } else { format!(" ({})", c.xkb_variant) },
                    c.timezone, c.desktop.clone().unwrap_or_else(|| "the disc's own".into()),
                    if c.agents.is_empty() { "none".into() } else { c.agents.join(", ") }
                ));
                warn.set_text(&format!("Everything on {} will be erased.", c.disk));
            }
            if i == 5 {
                show(6);
                start_install();
                return;
            }
            show(i + 1);
        });
    }

    let right = gtk::Box::new(gtk::Orientation::Vertical, 0);
    right.append(&stack);
    right.append(&nav);
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.append(&side);
    root.append(&right);
    win.set_child(Some(&root));
    win.present();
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
}
