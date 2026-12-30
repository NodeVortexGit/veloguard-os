//! The hot-swappable core — runtime brain selection.
//!
//! VeloGuard's "which brain" is changed ONLY by explicit commands (`veloguard
//! use|model`). Nothing here ever changes on its own. The run pipeline reads
//! this state fresh on every action, so a swap takes effect on the very next
//! command.
//!
//! Per provider:
//!   snn     a filesystem path to the model weights
//!   claude  a model id + an API key (credentials.json, 0600, or read from
//!           ANTHROPIC_API_KEY / VELOGUARD_CLAUDE_KEY; never logged)
//!   ollama  a model id + a host URL (default 127.0.0.1:11434; nothing leaves)
//!
//! What wins:
//!   model   $VELOGUARD_<PROVIDER>_MODEL  >  stored model  >  built-in default
//!   host    $VELOGUARD_<PROVIDER>_HOST   >  stored host   >  built-in default
//!   key     $VELOGUARD_CLAUDE_KEY / $ANTHROPIC_API_KEY  >  credentials.json
//!   active  --adapter flag  >  stored active  >  config.json default  >  mock

use crate::{agent_plugins, sys};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

pub use crate::audit::state_dir;

/// AI planes built in: offline keywords, the local SNN brain, and the opt-in
/// reasoning brains (Claude by API, Ollama locally). Agents come from plugins.
pub const BUILT_IN: &[&str] = &["mock", "snn", "claude", "ollama"];
pub const DEFAULT_OLLAMA_HOST: &str = "http://127.0.0.1:11434";

pub fn default_model(provider: &str) -> Option<&'static str> {
    match provider {
        "claude" => Some("claude-sonnet-5"),
        "ollama" => Some("llama3.1"),
        _ => None, // snn: a path, resolved lazily (~/.config/veloguard/snn/)
    }
}

/// Built-in planes + every agent plugin (claude-code, codex, kimi, …).
pub fn providers() -> Vec<String> {
    let mut out: Vec<String> = BUILT_IN.iter().map(|s| s.to_string()).collect();
    out.extend(agent_plugins::load_all().into_iter().map(|p| p.name).filter(|n| !BUILT_IN.contains(&n.as_str())));
    out
}

pub fn is_agent(provider: &str) -> bool {
    !BUILT_IN.contains(&provider) && agent_plugins::get(provider).is_some()
}

fn load(path: &Path) -> Map<String, Value> {
    std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned()).unwrap_or_default()
}

fn state_file() -> PathBuf {
    state_dir().join("state.json")
}

fn cred_file() -> PathBuf {
    state_dir().join("credentials.json")
}

/// Keep the file's own mode (0644 for a new one: the folder is private).
fn save(path: &Path, m: &Map<String, Value>, mode: Option<u32>) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let mode = mode.unwrap_or_else(|| std::fs::metadata(path).map(|m| m.permissions().mode() & 0o777).unwrap_or(0o644));
    let text = serde_json::to_string_pretty(m).map_err(|e| e.to_string())?;
    sys::write_file(path, text.as_bytes(), mode).map_err(|e| format!("can't write {}: {e}", path.display()))
}

fn put(section: Option<&str>, key: &str, value: &str) -> Result<(), String> {
    let f = state_file();
    let mut s = load(&f);
    match section {
        None => { s.insert(key.into(), value.into()); }
        Some(sec) => {
            let m = s.entry(sec).or_insert_with(|| Value::Object(Map::new()));
            if !m.is_object() { *m = Value::Object(Map::new()); }
            m[key] = value.into();
        }
    }
    save(&f, &s, None)
}

pub fn set_active(provider: &str) -> Result<(), String> {
    put(None, "active", provider)
}

/// For snn the model is a path; for claude/ollama and the agents, a model id.
pub fn set_model(provider: &str, model: &str) -> Result<(), String> {
    put(Some("models"), provider, model)
}

pub fn set_host(provider: &str, host: &str) -> Result<(), String> {
    put(Some("hosts"), provider, host)
}

/// Store an API key: 0600 from the first byte. Never printed or logged.
pub fn set_key(provider: &str, key: &str) -> Result<(), String> {
    let f = cred_file();
    let mut c = load(&f);
    c.insert(provider.into(), key.into());
    save(&f, &c, Some(0o600))
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

pub fn get_key(provider: &str) -> Option<String> {
    if provider == "claude" {
        if let Some(k) = env("VELOGUARD_CLAUDE_KEY").or_else(|| env("ANTHROPIC_API_KEY")) {
            return Some(k);
        }
    }
    load(&cred_file()).get(provider).and_then(Value::as_str).filter(|k| !k.is_empty()).map(String::from)
}

fn stored(section: &str, provider: &str) -> Option<String> {
    load(&state_file()).get(section)?.get(provider)?.as_str().filter(|v| !v.is_empty()).map(String::from)
}

/// The factory default in config.json (the stored choice wins over it).
pub fn configured() -> String {
    load(&crate::guard_home().join("config.json")).get("adapter").and_then(Value::as_str).unwrap_or("mock").to_string()
}

pub fn active(cli: Option<&str>) -> String {
    cli.filter(|c| !c.is_empty()).map(String::from)
        .or_else(|| load(&state_file()).get("active").and_then(Value::as_str).filter(|a| !a.is_empty()).map(String::from))
        .unwrap_or_else(configured)
}

fn env_name(provider: &str, what: &str) -> String {
    format!("VELOGUARD_{}_{what}", provider.to_uppercase().replace('-', "_"))
}

pub fn model_for(provider: &str) -> Option<String> {
    env(&env_name(provider, "MODEL")).or_else(|| stored("models", provider)).or_else(|| default_model(provider).map(String::from))
}

pub fn host_for(provider: &str) -> Option<String> {
    env(&env_name(provider, "HOST")).or_else(|| stored("hosts", provider))
        .or_else(|| (provider == "ollama").then(|| DEFAULT_OLLAMA_HOST.to_string()))
}

/// What a brain needs to start.
#[derive(Default, Clone)]
pub struct Cfg {
    pub model: Option<String>,
    pub host: Option<String>,
    pub key: Option<String>,
}

pub fn config_for(provider: &str) -> Cfg {
    match provider {
        "snn" => Cfg { model: model_for("snn"), ..Default::default() },
        "claude" => Cfg { model: model_for("claude"), key: get_key("claude"), ..Default::default() },
        "ollama" => Cfg { model: model_for("ollama"), host: host_for("ollama"), ..Default::default() },
        // No stored model = the agent's own default (its config, its sign-in).
        p if is_agent(p) => Cfg { model: stored("models", p).or_else(|| env(&env_name(p, "MODEL"))), ..Default::default() },
        _ => Cfg::default(),
    }
}
