//! VeloGuardOS's guard.
//!
//! The AI proposes, the guard decides: a brain (ai.rs) turns an intent into a
//! typed action (actions.rs), the policy judges it (policy.rs), the person says
//! yes where it matters, the executor (executor.rs) is the only code that
//! touches the kernel, and everything is on record (audit.rs). Agents reach the
//! same road through the MCP server (mcp.rs → dispatch.rs).

use std::path::PathBuf;

pub mod actions;
pub mod agent;
pub mod agent_plugins;
pub mod agentid;
pub mod ai;
pub mod analyst;
pub mod approve;
pub mod audit;
pub mod authchan;
pub mod cli;
pub mod cmdguard;
pub mod dispatch;
pub mod elevate;
pub mod elevation;
pub mod executor;
pub mod honeypot;
pub mod hook;
pub mod http;
pub mod incident;
pub mod integrity;
pub mod ip;
pub mod mcp;
pub mod memory;
pub mod microvm;
pub mod netclass;
pub mod osstate;
pub mod owner_prompt;
pub mod policy;
pub mod procs;
pub mod pyjson;
pub mod shlex;
pub mod state;
pub mod sys;
pub mod sysdeploy;
pub mod tools;
pub mod update;
pub mod updater;
pub mod vlayer;
pub mod watch;
pub mod wizard;

/// The guard's install dir (holds policy.json, config.json, keys/ and bin/):
/// $VELOGUARD_HOME, else the dir above this program (/opt/veloguard/bin/x →
/// /opt/veloguard), else /opt/veloguard.
pub fn guard_home() -> PathBuf {
    if let Some(h) = std::env::var("VELOGUARD_HOME").ok().filter(|h| !h.is_empty()) {
        return PathBuf::from(h);
    }
    std::env::current_exe().ok().and_then(|e| e.canonicalize().ok()).and_then(|e| Some(e.parent()?.parent()?.to_path_buf()))
        .filter(|h| h.join("policy.json").is_file()).unwrap_or_else(|| PathBuf::from("/opt/veloguard"))
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// VeloGuard's version: the VERSION file it was installed with.
pub fn version() -> String {
    std::fs::read_to_string(guard_home().join("VERSION")).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).unwrap_or(VERSION.into())
}
