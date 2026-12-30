//! veloguard-ai-usage — how much every AI agent on this machine used today.
//!
//! Read from each agent's own local session logs (nothing leaves the machine):
//!
//!   Claude Code  ~/.claude/projects/**.jsonl     exact (per response, deduplicated)
//!                + the current 5-hour block
//!   Codex        ~/.codex/sessions/**.jsonl       exact (token_count events)
//!                + its 5-hour / weekly rate-limit use, as Codex reports it
//!   everything else that logs tokens — Kimi Code, Hermes, OpenClaw,
//!   Antigravity, Gemini CLI, Mistral Vibe, opencode, Qwen Code, Goose, Amp,
//!   Cursor agent, Copilot CLI, Factory Droid, Crush… — read generically from
//!   their session files ("≈": token fields found in the logs)
//!
//! Plan usage — each subscription's own limits, the bars on hover:
//!   Claude Code  session (5 h) + week   from VeloGuard's Claude Code plugin, which
//!                                       saves what Claude Code reports (no token read)
//!   Codex        5 h + week             what Codex reports with every turn (its logs)
//!   Kimi Code    session + month        veloguard-kimi-usage asks Kimi Code's own local
//!                                       server (loopback, every 5 min) → kimi.json
//!
//!   veloguard-ai-usage              # a table
//!   veloguard-ai-usage --details    # the same, per agent with sessions
//!   veloguard-ai-usage --waybar     # the bar module (JSON): the logo (CSS, by
//!                                   # class) of the subscription in use now — the
//!                                   # last one used; OpenClaw on Kimi counts as
//!                                   # Kimi — and its session %
//!   veloguard-ai-usage --plans      # plan usage as JSON (the quick panel)
//!   veloguard-ai-usage --json
use std::collections::{BTreeSet, HashMap, HashSet};
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{Value, json};

use crate::glob;
use crate::util::{dumps, home, local_time, now, own_session, parse_iso, today_start, which};

const MAX_AGE: f64 = 36.0 * 3600.0; // only files touched recently are read
const BLOCK: f64 = 5.0 * 3600.0;

const GENERIC: &[(&str, &str, &[&str])] = &[
    ("kimi", "Kimi Code", &["~/.kimi-code/sessions/**/*.jsonl", "~/.kimi-code/sessions/**/*.json", "~/.kimi/sessions/**/*.jsonl"]),
    ("hermes", "Hermes", &["~/.hermes/sessions/**/*.json*", "~/.hermes/logs/**/*.jsonl", "~/.hermes/usage*.jsonl"]),
    ("openclaw", "OpenClaw", &["~/.openclaw/agents/*/sessions/**/*.jsonl", "~/.openclaw/sessions/**/*.jsonl"]),
    ("antigravity", "Antigravity", &["~/.gemini/antigravity/**/*.json*", "~/.antigravity/**/*.jsonl", "~/.config/Antigravity/**/sessions/**/*.json*"]),
    ("gemini", "Gemini CLI", &["~/.gemini/tmp/**/*.json*"]),
    ("vibe", "Mistral Vibe", &["~/.vibe/**/*.json*", "~/.config/vibe/**/*.jsonl"]),
    ("opencode", "opencode", &["~/.local/share/opencode/storage/message/**/*.json"]),
    ("qwen", "Qwen Code", &["~/.qwen/tmp/**/*.json*"]),
    ("goose", "Goose", &["~/.local/share/goose/sessions/**/*.jsonl"]),
    ("amp", "Amp", &["~/.local/share/amp/**/*.json*", "~/.amp/**/*.jsonl"]),
    ("cursor", "Cursor agent", &["~/.cursor/**/*.jsonl"]),
    ("copilot", "Copilot CLI", &["~/.copilot/**/*.jsonl"]),
    ("droid", "Factory Droid", &["~/.factory/sessions/**/*.jsonl"]),
    ("crush", "Crush", &["~/.local/share/crush/**/*.jsonl"]),
    ("aider", "Aider", &["~/.aider/**/*.jsonl"]),
];
const IN_KEYS: &[&str] = &["input_tokens", "prompt_tokens", "inputTokens", "promptTokens", "promptTokenCount", "input"];
const OUT_KEYS: &[&str] = &["output_tokens", "completion_tokens", "outputTokens", "completionTokens", "candidatesTokenCount",
                            "output", "reasoning_output_tokens", "reasoning", "thoughtsTokenCount"];
const CACHE_KEYS: &[&str] = &["cache_read_input_tokens", "cache_creation_input_tokens", "cached_input_tokens",
                              "cachedContentTokenCount", "cache_read", "cache_write", "read", "write"];
const NESTED: &[&str] = &["usage", "tokens", "token_usage", "usageMetadata", "tokenUsage", "info", "message", "metadata",
                          "response", "stats"];

/// A count, however the log wrote it; 0 when it isn't one.
fn count(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_i64().unwrap_or_else(|| n.as_f64().unwrap_or(0.0) as i64),
        Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

fn time_of(o: &Value, otherwise: f64) -> f64 {
    for k in ["timestamp", "created_at", "createdAt", "time", "ts", "date"] {
        match o.get(k) {
            Some(Value::Number(n)) => {
                let t = n.as_f64().unwrap_or(0.0);
                return if t > 1e12 { t / 1000.0 } else { t };
            }
            Some(Value::String(s)) => {
                if let Some(t) = parse_iso(s) {
                    return t;
                }
            }
            _ => {}
        }
    }
    otherwise
}

/// The files these patterns name that changed lately, with when they did.
fn recent(patterns: &[&str]) -> Vec<(PathBuf, f64)> {
    let (n, h) = (now(), home());
    let mut out = BTreeSet::new();
    for p in patterns {
        out.extend(glob::files(&h.join(p.trim_start_matches("~/"))));
    }
    out.into_iter()
        .filter_map(|f| {
            let t = std::fs::metadata(&f).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs_f64();
            (n - t < MAX_AGE).then_some((f, t))
        })
        .collect()
}

/// Every JSON object in a log: one per line, or the file's own.
fn each(f: &Path, mut take: impl FnMut(&Value)) {
    let Ok(file) = std::fs::File::open(f) else { return };
    if f.extension().is_some_and(|e| e == "jsonl") {
        let mut r = std::io::BufReader::with_capacity(1 << 16, file);
        let mut line = Vec::new();
        while r.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) {
            let l = line.trim_ascii();
            if l.first() == Some(&b'{') {
                let v = serde_json::from_slice(l).or_else(|_| serde_json::from_str(&String::from_utf8_lossy(l)));
                if let Ok(v @ Value::Object(_)) = v {
                    take(&v);
                }
            }
            line.clear();
        }
    } else if let Ok(v) = serde_json::from_reader::<_, Value>(std::io::BufReader::new(file)) {
        match &v {
            Value::Array(a) => a.iter().filter(|x| x.is_object()).for_each(take),
            Value::Object(_) => take(&v),
            _ => {}
        }
    }
}

#[derive(Default)]
struct Row {
    name: &'static str,
    label: &'static str,
    exact: bool,
    input: i64,
    output: i64,
    cache: i64,
    total: i64,
    sessions: HashSet<String>,
    last: f64,
    block: i64,
    block_reset: Option<f64>,
    limits: Option<Value>,
    limits_ts: f64,
}

fn row(name: &'static str, label: &'static str, exact: bool) -> Row {
    Row { name, label, exact, ..Row::default() }
}

// --- Claude Code -------------------------------------------------------------
fn claude() -> Row {
    let mut r = row("claude-code", "Claude Code", true);
    let start = today_start();
    let mut seen = HashSet::new();
    let mut events: Vec<(f64, i64)> = Vec::new();
    for (f, mtime) in recent(&["~/.claude/projects/**/*.jsonl", "~/.config/claude/projects/**/*.jsonl"]) {
        each(&f, |o| {
            let Some(m) = o.get("message").filter(|m| m.is_object()) else { return };
            let Some(u) = m.get("usage").filter(|u| u.is_object()) else { return };
            let id = |v: Option<&Value>| v.filter(|v| !v.is_null()).map(|v| v.to_string());
            if !seen.insert((id(m.get("id")), id(o.get("requestId")))) {
                return;
            }
            let t = time_of(o, mtime);
            let [i, out, made, read] = ["input_tokens", "output_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"]
                .map(|k| count(u.get(k)));
            events.push((t, i + out + made + read));
            if t >= start {
                r.input += i;
                r.output += out;
                r.cache += made + read;
                r.sessions.insert(o.get("sessionId").and_then(Value::as_str).map_or_else(|| f.to_string_lossy().into_owned(), str::to_string));
                r.last = r.last.max(t);
            }
        });
    }
    // the current 5-hour block (starts at the hour of its first message)
    events.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut began: Option<f64> = None;
    for (t, _) in &events {
        if began.is_none_or(|b| *t >= b + BLOCK) {
            began = Some(t - t.rem_euclid(3600.0));
        }
    }
    if let Some(b) = began.filter(|b| now() < b + BLOCK) {
        r.block = events.iter().filter(|(t, _)| *t >= b).map(|(_, n)| n).sum();
        r.block_reset = Some(b + BLOCK);
    }
    r
}

// --- Codex ---------------------------------------------------------------------
fn codex() -> Row {
    let mut r = row("codex", "Codex", true);
    let start = today_start();
    for (f, mtime) in recent(&["~/.codex/sessions/**/*.jsonl", "~/.codex/archived_sessions/**/*.jsonl"]) {
        each(&f, |o| {
            let Some(p) = o.get("payload").filter(|p| p.get("type").and_then(Value::as_str) == Some("token_count")) else { return };
            let t = time_of(o, mtime);
            if let Some(last) = p.pointer("/info/last_token_usage").and_then(Value::as_object).filter(|l| t >= start && !l.is_empty()) {
                let cached = count(last.get("cached_input_tokens"));
                r.input += count(last.get("input_tokens")) - cached;
                r.cache += cached;
                r.output += count(last.get("output_tokens"));
                r.sessions.insert(f.to_string_lossy().into_owned());
                r.last = r.last.max(t);
            }
            if let Some(l) = p.get("rate_limits").filter(|l| l.as_object().is_some_and(|l| !l.is_empty()) && t >= r.limits_ts) {
                r.limits = Some(l.clone());
                r.limits_ts = t;
            }
        });
    }
    r
}

// --- anything else that logs tokens -------------------------------------------
fn walk(o: &Value, acc: &mut [i64; 3], depth: usize) {
    let Some(m) = o.as_object().filter(|_| depth <= 6) else { return };
    let num = |k: &&str| m.get(*k).and_then(Value::as_f64);
    let input = IN_KEYS.iter().find_map(|k| num(k));
    let outs: Vec<f64> = OUT_KEYS.iter().filter_map(|k| num(k)).collect();
    if input.is_some() || !outs.is_empty() {
        acc[0] += input.unwrap_or(0.0) as i64;
        acc[1] += outs.iter().sum::<f64>() as i64;
        acc[2] += CACHE_KEYS.iter().filter_map(|k| num(k)).sum::<f64>() as i64;
        if let Some(c) = m.get("cache").and_then(Value::as_object) {
            acc[2] += c.values().filter_map(Value::as_f64).sum::<f64>() as i64;
        }
        return;
    }
    for (_, v) in m.iter().filter(|(k, _)| NESTED.contains(&k.as_str())) {
        walk(v, acc, depth + 1);
    }
}

fn generic(name: &'static str, label: &'static str, patterns: &[&str]) -> Row {
    let mut r = row(name, label, false);
    let start = today_start();
    for (f, mtime) in recent(patterns) {
        let mut seen = HashSet::new();
        each(&f, |o| {
            let truthy = |v: &&Value| !matches!(v, Value::Null | Value::Bool(false)) && v.as_str() != Some("") && v.as_f64() != Some(0.0);
            if let Some(id) = ["id", "message_id", "requestId"].iter().find_map(|k| o.get(*k).filter(truthy))
                && !seen.insert(id.to_string())
            {
                return;
            }
            let t = time_of(o, mtime);
            if t < start {
                return;
            }
            let mut acc = [0i64; 3];
            walk(o, &mut acc, 0);
            if acc[0] != 0 || acc[1] != 0 {
                r.input += acc[0];
                r.output += acc[1];
                r.cache += acc[2];
                r.sessions.insert(f.to_string_lossy().into_owned());
                r.last = r.last.max(t);
            }
        });
    }
    r
}

fn collect() -> Vec<Row> {
    let mut rows = vec![claude(), codex()];
    rows.extend(GENERIC.iter().map(|(n, l, p)| generic(n, l, p)));
    for r in &mut rows {
        r.total = r.input + r.output + r.cache;
    }
    rows.retain(|r| r.total != 0 || r.name == "claude-code" || r.name == "codex");
    rows
}

// --- plan usage: each subscription's own windows ------------------------------
struct Window {
    name: String,
    session: bool,
    percent: Option<f64>,
    resets: Option<f64>,
    resets_text: String,
}

fn window(name: &str, session: bool, percent: Option<f64>, resets: Option<f64>) -> Window {
    // the window reset since the reading
    let (percent, resets) = match resets.filter(|r| *r != 0.0) {
        Some(r) if r < now() => (Some(0.0), None),
        r => (percent, r),
    };
    let percent = percent.map(|p| format!("{p:.1}").parse().unwrap_or(p));
    Window { name: name.into(), session, percent, resets, resets_text: when(resets) }
}

/// Each subscription as its own usage page shows it: its colour, its favicon,
/// its windows' names (Claude: "Current session" + "Weekly"; Codex: "5h limit"
/// + "Weekly limit"; Kimi Code: "Session" + "Monthly").
struct Plan {
    agent: &'static str,
    label: &'static str,
    color: &'static str,
    glyph: &'static str,
    windows: Vec<Window>,
    note: String,
    updated: Option<f64>,
    current: bool,
}

const PLANS: &[(&str, &str, &str, &str)] = &[
    ("claude-code", "Claude Code", "#d97757", "\u{273b}"),
    ("codex", "Codex", "#e8e8ec", "\u{f02d9}"),
    ("kimi", "Kimi Code", "#1783ff", "\u{f0594}"),
];

fn plan(i: usize) -> Plan {
    let (agent, label, color, glyph) = PLANS[i];
    Plan { agent, label, color, glyph, windows: vec![], note: String::new(), updated: None, current: false }
}

fn cached(file: &str) -> Option<Value> {
    let t = std::fs::read_to_string(home().join(".cache/veloguard/usage").join(file)).ok()?;
    serde_json::from_str(&t).ok().filter(Value::is_object)
}

fn iso(v: Option<&Value>) -> Option<f64> {
    v.and_then(Value::as_str).and_then(parse_iso)
}

fn plan_claude() -> Plan {
    let mut out = plan(0);
    if let Some(d) = cached("claude-code.json") {
        for (key, name, session) in [("five_hour", "Current session", true), ("seven_day", "Weekly", false)] {
            if let Some(w) = d.get("windows").and_then(|w| w.get(key)).filter(|w| w.is_object()) {
                out.windows.push(window(name, session, w.get("percentUsed").and_then(Value::as_f64), iso(w.get("resetsAt"))));
            }
        }
        out.updated = iso(d.get("updated"));
    }
    if out.windows.is_empty() {
        out.note = "no reading yet — use Claude Code once (its plugin saves the numbers)".into();
    }
    out
}

fn plan_codex(cx: Option<&Row>) -> Plan {
    let mut out = plan(1);
    if let Some((lim, ts)) = cx.and_then(|c| Some((c.limits.as_ref()?, c.limits_ts))) {
        for v in ["primary", "secondary"].iter().filter_map(|k| lim.get(*k)) {
            let Some(used) = v.get("used_percent").and_then(Value::as_f64) else { continue };
            let minutes = count(v.get("window_minutes"));
            let short = minutes > 0 && minutes <= 600;
            let name = if short { "5h limit".into() } else if minutes >= 10_000 { "Weekly limit".into() } else { format!("{}h limit", minutes / 60) };
            let resets = v.get("resets_at").and_then(Value::as_f64)
                .or_else(|| v.get("resets_in_seconds").and_then(Value::as_f64).map(|s| ts + s));
            out.windows.push(window(&name, short, Some(used), resets));
        }
        out.updated = Some(ts);
    }
    if out.windows.is_empty() {
        out.note = "no reading yet — Codex reports its limits after your first turn".into();
    }
    out
}

/// Kimi's quota comes from its own local server (veloguard-kimi-usage) —
/// refresh in the background when the reading is stale; never block the bar.
fn refresh_kimi(d: Option<&Value>) {
    let age = now() - iso(d.and_then(|d| d.get("updated"))).unwrap_or(0.0);
    let signed_out = d.and_then(|d| d.get("auth")).and_then(Value::as_bool).unwrap_or(false);
    let every = if signed_out { 30.0 * 60.0 } else { 5.0 * 60.0 };
    if age < every || (which("kimi").is_none() && !home().join(".local/bin/kimi").exists()) {
        return;
    }
    let mut c = match which("veloguard-kimi-usage") {
        Some(p) => Command::new(p),
        None => {
            let Ok(me) = std::env::current_exe() else { return };
            let mut c = Command::new(me);
            c.arg("veloguard-kimi-usage");
            c
        }
    };
    let _ = own_session(c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())).spawn();
}

fn plan_kimi() -> Plan {
    let mut out = plan(2);
    let d = cached("kimi.json");
    if let Some(d) = &d {
        let used = |k: &str| d.get("usages").and_then(|u| u.get(k)).filter(|v| v.get("usedRatio").is_some_and(|r| !r.is_null()));
        // two bars, like Kimi Code's console: the session (5 h) and the month
        // (the week when there's no monthly figure)
        let long = ["monthTotal", "monthCode", "limit7d"].into_iter().find(|k| used(k).is_some());
        let named = [Some(("limit5h", "Session", true)),
                     long.map(|k| (k, if k == "limit7d" { "Weekly" } else { "Monthly" }, false))];
        for (key, name, session) in named.into_iter().flatten() {
            if let Some(v) = used(key) {
                let ratio = v.get("usedRatio").and_then(|r| r.as_f64().or_else(|| r.as_str()?.parse().ok()));
                out.windows.push(window(name, session, ratio.map(|r| 100.0 * r), iso(v.get("resetAt"))));
            }
        }
        out.updated = iso(d.get("updated"));
    }
    refresh_kimi(d.as_ref());
    if out.windows.is_empty() {
        out.note = d.as_ref().and_then(|d| d.get("error")).and_then(Value::as_str).unwrap_or("reading Kimi Code's quota…").into();
    }
    out
}

fn plans(rows: &[Row]) -> Vec<Plan> {
    let mut ps = vec![plan_claude(), plan_codex(rows.iter().find(|r| r.name == "codex")), plan_kimi()];
    let cur = current(rows, &ps);
    for p in &mut ps {
        p.current = Some(p.agent) == cur;
    }
    ps
}

// --- which subscription is in use right now: the bar's icon -------------------
/// OpenClaw spends whichever subscription its default model is on — Kimi's
/// when that model is a Kimi / Moonshot one.
fn openclaw_on_kimi() -> bool {
    std::fs::read_to_string(home().join(".openclaw/openclaw.json"))
        .is_ok_and(|t| { let t = t.to_lowercase(); t.contains("kimi") || t.contains("moonshot") })
}

fn running() -> Vec<&'static str> {
    let names: HashSet<String> = std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|e| std::fs::read_to_string(e.path().join("comm")).ok())
        .map(|c| c.trim().to_string())
        .collect();
    let any = |ps: &[&str]| ps.iter().any(|p| names.contains(*p));
    let mut on = Vec::new();
    if any(&["claude"]) { on.push("claude-code") }
    if any(&["codex"]) { on.push("codex") }
    if any(&["kimi", "kimi-code"]) || (any(&["openclaw"]) && openclaw_on_kimi()) { on.push("kimi") }
    on
}

/// The plan whose agent did something last (within half an hour); else the
/// one whose agent is open; else the one closest to its limit.
fn current(rows: &[Row], ps: &[Plan]) -> Option<&'static str> {
    let mut last: HashMap<&'static str, f64> = HashMap::new();
    let mut did = |a: &'static str, t: f64| { let e = last.entry(a).or_insert(0.0); *e = e.max(t); };
    for r in rows {
        if PLANS.iter().any(|p| p.0 == r.name) {
            did(r.name, r.last);
        } else if r.name == "openclaw" && openclaw_on_kimi() {
            did("kimi", r.last);
        }
    }
    for p in ps {
        if let Some(t) = p.updated.filter(|t| *t != 0.0) {
            did(p.agent, t);
        }
    }
    let at = |a: &str| last.get(a).copied().unwrap_or(0.0);
    let latest = |of: &mut dyn Iterator<Item = &'static str>| of.max_by(|a, b| at(a).total_cmp(&at(b)));
    let n = now();
    latest(&mut PLANS.iter().map(|p| p.0).filter(|a| last.contains_key(a) && n - at(a) < 30.0 * 60.0))
        .or_else(|| latest(&mut running().into_iter()))
        .or_else(|| {
            ps.iter()
                .flat_map(|p| p.windows.iter().filter_map(|w| Some((w.percent?, p.agent))))
                .max_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)))
                .map(|b| b.1)
        })
}

/// The short window (Claude/Kimi "session", Codex "5 h"); else the first.
fn session_percent(p: &Plan) -> Option<f64> {
    let known = || p.windows.iter().filter(|w| w.percent.is_some());
    known().find(|w| w.session).or_else(|| known().next())?.percent
}

// --- words ----------------------------------------------------------------------
const BAR: usize = 30;

fn bar(percent: Option<f64>, color: &str) -> String {
    let empty = |n: usize| format!("<span color='#3a4058'>{}</span>", "━".repeat(n));
    let Some(p) = percent else { return empty(BAR) };
    let filled = (BAR as f64 * p / 100.0).round_ties_even().clamp(0.0, BAR as f64) as usize;
    let color = if p >= 90.0 { "#f26d7d" } else { color }; // nearly out — red, whatever the brand
    format!("<span color='{color}'>{}</span>{}", "━".repeat(filled), empty(BAR - filled))
}

/// "Resets in 2 hr 14 min" within a day, else "Resets Fri 10:00".
fn when(ts: Option<f64>) -> String {
    let Some(ts) = ts else { return String::new() };
    let left = ts - now();
    if left <= 0.0 {
        return "Resets now".into();
    }
    if left < 86_400.0 {
        let (h, m) = (left as i64 / 3600, left as i64 % 3600 / 60);
        return if h > 0 { format!("Resets in {h} hr {m} min") } else { format!("Resets in {} min", m.max(1)) };
    }
    format!("Resets {}", local_time(ts, "%a %H:%M"))
}

fn plans_tooltip(ps: &[Plan]) -> String {
    let mut out: Vec<String> = Vec::new();
    for p in ps {
        let now = if p.current { "  <span color='#6a7290'>· now</span>" } else { "" };
        out.push(format!("<span size='large'><span color='{}'>{}</span> <b>{}</b></span>{now}", p.color, p.glyph, p.label));
        if p.windows.is_empty() {
            out.push(format!("<span color='#6a7290'>{}</span>", crate::util::html_escape(&p.note)));
        }
        for w in &p.windows {
            let pct = w.percent.map_or("?".to_string(), |p| format!("{p:.0}% used"));
            out.push(format!("{:<1$}{pct}", w.name, BAR.saturating_sub(pct.chars().count())));
            out.push(format!("<span size='large'>{}</span>", bar(w.percent, p.color)));
            out.push(format!("<span color='#8a93b0'>{}</span>", w.resets_text));
        }
        out.push(String::new());
    }
    out.pop();
    out.join("\n")
}

fn human(n: i64) -> String {
    for (unit, div) in [("B", 1e9), ("M", 1e6), ("k", 1e3)] {
        if n as f64 >= div {
            return format!("{:.1}{unit}", n as f64 / div).replace(".0", "");
        }
    }
    n.to_string()
}

fn limits_text(lim: Option<&Value>) -> String {
    let Some(lim) = lim else { return String::new() };
    [("primary", "5h"), ("secondary", "week")]
        .iter()
        .filter_map(|(k, label)| {
            let v = lim.get(*k)?;
            let used = v.get("used_percent")?.as_f64()?;
            let minutes = count(v.get("window_minutes"));
            let label = if minutes == 300 { "5h" } else if minutes >= 10_000 { "week" } else { label };
            Some(format!("{label} {used:.0}%"))
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn clock(ts: Option<f64>) -> String {
    local_time(ts.unwrap_or(0.0), "%H:%M")
}

// --- the forms ------------------------------------------------------------------
fn plans_json(ps: &[Plan]) -> Value {
    ps.iter()
        .map(|p| {
            let windows: Vec<Value> = p.windows.iter().map(|w| json!({
                "name": w.name, "kind": if w.session { "session" } else { "long" }, "percent": w.percent,
                "resets": w.resets, "resets_text": w.resets_text,
            })).collect();
            json!({ "agent": p.agent, "label": p.label, "windows": windows, "note": p.note, "color": p.color,
                    "icon": format!("/usr/share/veloguard/agents/icons/{}.png", p.agent),
                    "updated": p.updated, "current": p.current })
        })
        .collect()
}

fn rows_json(rows: &[Row]) -> Value {
    rows.iter()
        .map(|r| {
            let mut v = json!({
                "name": r.name, "label": r.label, "exact": r.exact, "input": r.input, "output": r.output, "cache": r.cache,
                "total": r.total, "sessions": r.sessions.len(), "last": r.last, "block": r.block, "block_reset": r.block_reset,
                "limits": r.limits,
            });
            if r.name == "codex" {
                v["limits_ts"] = json!(r.limits_ts);
            }
            v
        })
        .collect()
}

fn waybar(rows: &[&Row], ps: &[Plan], total: i64) -> Value {
    let lines: Vec<String> = rows
        .iter()
        .map(|r| {
            let mut line = format!("{:<13} {}{:>7}  ({} in · {} out · {} cache)", r.label, if r.exact { "" } else { "≈" },
                                   human(r.total), human(r.input), human(r.output), human(r.cache));
            let mut extra = Vec::new();
            if r.block != 0 {
                extra.push(format!("5h block {}, resets {}", human(r.block), clock(r.block_reset)));
            }
            let lim = limits_text(r.limits.as_ref());
            if !lim.is_empty() {
                extra.push(format!("limits {lim}"));
            }
            if !extra.is_empty() {
                line += &format!("\n              {}", extra.join(" · "));
            }
            line
        })
        .collect();
    let all: Vec<f64> = ps.iter().flat_map(|p| p.windows.iter().filter_map(|w| w.percent)).collect();
    let session = ps.iter().flat_map(|p| p.windows.iter().filter(|w| w.session).filter_map(|w| w.percent)).reduce(f64::max);
    let tip = format!(
        "<tt>{}</tt>\n\n<b>Tokens today</b> (from each agent's logs)\n<tt>{}</tt>\n\nClick: the quick panel's usage view · right-click: open your agent",
        plans_tooltip(ps), if lines.is_empty() { "nothing yet".to_string() } else { lines.join("\n") }
    );
    let cur = ps.iter().find(|p| p.current);
    let robot = "\u{f06a9}";
    let text = match (cur, session) {
        (Some(p), _) => session_percent(p).map_or("–".to_string(), |p| format!("{p:.0}%")), // the logo is the module's CSS
        (None, Some(s)) => format!("{robot} {s:.0}%"),
        _ if total != 0 => format!("{robot} {}", human(total)),
        _ => robot.to_string(),
    };
    let state = if all.iter().any(|p| *p >= 85.0) { "high" } else if !all.is_empty() || total != 0 { "active" } else { "idle" };
    let mut class = vec![state];
    class.extend(cur.map(|p| p.agent));
    json!({ "text": text, "tooltip": tip, "class": class })
}

pub fn main(args: &[String]) -> i32 {
    let has = |f: &str| args.iter().any(|a| a == f);
    let rows = collect();
    let total: i64 = rows.iter().map(|r| r.total).sum();
    let ps = plans(&rows);
    let mut by_use: Vec<&Row> = rows.iter().collect();
    by_use.sort_by_key(|r| -r.total);
    if has("--plans") {
        println!("{}", dumps(&plans_json(&ps)));
        return 0;
    }
    if has("--json") {
        println!("{}", dumps(&rows_json(&rows)));
        return 0;
    }
    if has("--waybar") {
        println!("{}", dumps(&waybar(&by_use, &ps, total)));
        return 0;
    }
    println!("AI usage today — {} tokens across {} agent(s)\n", human(total), rows.iter().filter(|r| r.total != 0).count());
    println!("  {:<14}{:>9}{:>9}{:>9}{:>9}  sessions", "agent", "total", "input", "output", "cache");
    for r in by_use {
        println!("  {:<13}{}{:>9}{:>9}{:>9}{:>9}  {}", r.label, if r.exact { " " } else { "≈" }, human(r.total), human(r.input),
                 human(r.output), human(r.cache), r.sessions.len());
        if has("--details") {
            if r.block != 0 {
                println!("      current 5h block: {}, resets {}", human(r.block), clock(r.block_reset));
            }
            let lim = limits_text(r.limits.as_ref());
            if !lim.is_empty() {
                println!("      rate limits (as {} reports): {lim}", r.label);
            }
        }
    }
    println!("\n  ≈ read generically from that agent's logs; exact counts for Claude Code and Codex.");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_for_people() {
        for (n, s) in [(0, "0"), (999, "999"), (1000, "1k"), (1500, "1.5k"), (12_345_678, "12.3M"), (2_000_000_000, "2B")] {
            assert_eq!(human(n), s);
        }
    }

    #[test]
    fn tokens_are_found_in_any_agents_log() {
        let mut acc = [0; 3];
        walk(&json!({ "message": { "usage": { "input_tokens": 10, "output_tokens": 5, "cache_read": 7 } } }), &mut acc, 0);
        walk(&json!({ "tokens": { "input": 3, "output": 2, "reasoning": 1, "cache": { "read": 4, "write": 6 } } }), &mut acc, 0);
        walk(&json!({ "somewhere": { "input_tokens": 99 } }), &mut acc, 0);
        assert_eq!(acc, [13, 8, 17]);
    }

    #[test]
    fn the_bar_fills_and_turns_red() {
        assert_eq!(bar(Some(50.0), "#fff").matches('━').count(), BAR);
        assert!(bar(Some(50.0), "#fff").contains("'#fff'") && bar(Some(95.0), "#fff").contains("#f26d7d"));
        assert!(!bar(None, "#fff").contains("#fff"));
    }

    #[test]
    fn a_window_that_reset_since_starts_over() {
        let w = window("Weekly", false, Some(80.0), Some(now() - 60.0));
        assert_eq!((w.percent, w.resets), (Some(0.0), None));
        assert!(window("x", true, Some(33.333), Some(now() + 7000.0)).resets_text.starts_with("Resets in 1 hr"));
    }
}
