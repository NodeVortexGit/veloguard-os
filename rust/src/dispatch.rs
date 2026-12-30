//! One guarded road to the kernel — used by the MCP server and the agent loop.
//!
//! Every mutating tool call becomes an Action that passes the SAME guard the
//! command line uses: validate → policy → consent (by autonomy) → execute →
//! audit. There is no back door. Read tools never mutate and are always allowed.
//!
//! Autonomy levels:
//!   read     mutating tools disabled entirely
//!   guarded  protective actions run; destructive ones need an interactive yes
//!   full     destructive actions auto-approved (the session is standing
//!            consent); a policy DENY still blocks, everything is still audited
//!
//! "Op" tools (root, processes, services) have their own guard: root always
//! goes to the person's Approve in the root dialog (autonomy never stands in for
//! it — only a grant the person approved does), and signalling a protected
//! process or stopping a guard unit is put to the person as an Approve/Deny
//! pop-up. `ctx` carries who is calling (agentid) and from where.

use crate::actions::{Action, ActionType};
use crate::elevation::{self, Ctx};
use crate::executor::Executor;
use crate::policy::{self, Decision, Verdict};
use crate::tools::{self, Kind};
use crate::updater::Updater;
use crate::{approve, audit, authchan, incident, memory, netclass, osstate, procs, state, sys};
use serde_json::{Value, json};

pub const AUTONOMY: &[&str] = &["read", "guarded", "full"];

/// How a call is made.
#[derive(Default)]
pub struct Call<'a> {
    /// Touch the kernel for real (default: say what would run).
    pub apply: bool,
    pub autonomy: &'a str,
    /// Who the audit log says asked: "mcp", "agent"…
    pub source: &'a str,
    pub ctx: Option<&'a Ctx>,
    /// Puts a destructive action to the person; without it, nobody was asked.
    pub confirm: Option<&'a dyn Fn(&Action, &Decision) -> bool>,
}

/// One tool call, through the guard. Always an answer: {"ok", …}.
pub fn execute(name: &str, args: &Value, c: &Call) -> Value {
    let Some(tool) = tools::get(name) else { return json!({"ok": false, "error": format!("unknown tool: {name}")}) };
    let r = match tool.kind {
        Kind::Op { mutating: true } | Kind::Action if c.autonomy == "read" => {
            return json!({"ok": false, "status": "read_only", "reason": "autonomy=read: mutating tools are disabled"});
        }
        Kind::Read => read(name, args),
        Kind::Op { .. } => op(name, args, &c.ctx.cloned().unwrap_or_default()),
        Kind::Action => return act(name, args, c),
    };
    r.unwrap_or_else(|e| json!({"ok": false, "status": "invalid", "error": e}))
}

/// Another field or two on an audit entry.
fn with(base: &Value, extra: Value) -> Value {
    let mut e = base.clone();
    for (k, v) in extra.as_object().cloned().unwrap_or_default() { e[k] = v; }
    e
}

// --- the guard's actions ------------------------------------------------------------

fn act(name: &str, args: &Value, c: &Call) -> Value {
    let kind = ActionType::from_name(name).unwrap_or(ActionType::Noop); // tool names mirror the action types
    let mut a = Action::new(kind, args.clone());
    if let Err(e) = a.validate() {
        return json!({"ok": false, "status": "invalid", "error": e});
    }
    let path = policy::default_path();
    let d = policy::evaluate(&path, &a);
    let base = json!({"source": c.source, "tool": name, "params": a.params, "verdict": d.verdict.name(), "reason": d.reason,
                      "autonomy": c.autonomy, "apply": c.apply});
    let rec = |extra: Value| audit::record(with(&base, extra));
    match d.verdict {
        Verdict::Deny => {
            rec(json!({"result": "denied"}));
            return json!({"ok": false, "status": "denied", "reason": d.reason});
        }
        Verdict::NeedsApproval if c.autonomy != "full" && !c.confirm.is_some_and(|ask| ask(&a, &d)) => {
            rec(json!({"result": "needs_approval"}));
            return json!({"ok": false, "status": "needs_approval",
                          "reason": "destructive — needs autonomy=full or an interactive yes"});
        }
        _ => {}
    }
    // Seal the approved action: the executor refuses it if the seal doesn't
    // match, so an injected or forged action can't reach the kernel.
    match Executor::sealed(c.apply, &a, authchan::seal(&a)).run(&a) {
        Err(e) => {
            // Failed or self-protected (a tunnel refused, or rolled back): on
            // record like every other decision, and a clean answer.
            rec(json!({"result": "failed", "error": e}));
            json!({"ok": false, "status": "failed", "error": e})
        }
        Ok(out) => {
            policy::record(&path, &a);
            rec(json!({"result": "executed", "output": out}));
            if c.apply && matches!(kind, ActionType::Quarantine | ActionType::KillQuarantine) {
                // A suspicious process: an incident to look into with the agent
                // of the person's choice ("Investigate with …" on the desktop).
                let did = if kind == ActionType::Quarantine { "quarantined" } else { "killed" };
                let details = json!({"tool": name, "params": a.params, "source": c.source, "output": out, "reason": d.reason});
                if let Err(e) = incident::save("quarantine", &format!("Process {did}: {}", a.text("target")), details, true) {
                    eprintln!("veloguard: {e}");
                }
            }
            json!({"ok": true, "status": "executed", "output": out})
        }
    }
}

// --- reading arguments ----------------------------------------------------------------

fn opt<'a>(a: &'a Value, k: &str, allowed: &[&str], default: &'a str) -> Result<&'a str, String> {
    match a.get(k) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::String(s)) if allowed.is_empty() || allowed.contains(&s.as_str()) => Ok(s.as_str()),
        Some(Value::String(_)) => Err(format!("{k} is one of {}", allowed.join(", "))),
        _ => Err(format!("{k} must be a string")),
    }
}

fn opt_str<'a>(a: &'a Value, k: &str) -> Result<Option<&'a str>, String> {
    Ok(Some(opt(a, k, &[], "")?).filter(|s| !s.is_empty()))
}

fn int(a: &Value, k: &str) -> Result<i64, String> {
    match a.get(k) {
        Some(Value::Number(n)) => n.as_i64().ok_or(format!("{k} must be a whole number")),
        Some(Value::String(s)) => s.trim().parse().map_err(|_| format!("{k} must be a whole number")),
        None | Some(Value::Null) => Err(format!("{k} is required")),
        _ => Err(format!("{k} must be a whole number")),
    }
}

fn wrap(v: Value) -> Value {
    if v.get("ok").is_some() { v } else { json!({"ok": true, "data": v}) }
}

// --- read-only tools --------------------------------------------------------------------

fn read(name: &str, a: &Value) -> Result<Value, String> {
    let num = |k, default, hi| elevation::num(a, k, default, 1, hi).map(|n| n as usize);
    let data = |v: Value| json!({"ok": true, "data": v});
    Ok(match name {
        "process_list" => data(procs::list(opt_str(a, "name")?, opt_str(a, "user")?,
                                           opt(a, "sort", &["cpu", "mem", "pid", "start", "name"], "cpu")?, num("limit", 40, 500)?, 300)),
        "process_info" => wrap(procs::info(int(a, "pid")? as i32)),
        "system_state" => data(osstate::system_state()),
        "network_state" => data(osstate::network_state()),
        "services" => wrap(osstate::services(opt(a, "scope", &["system", "user"], "system")?, opt_str(a, "unit")?,
                                             opt(a, "state", &["failed", "running", "all"], "failed")?, num("limit", 100, 1000)?)),
        "journal" => wrap(osstate::journal(opt_str(a, "unit")?, opt(a, "scope", &["system", "user"], "system")?,
                                           opt(a, "priority", osstate::PRIORITIES, "warning")?, num("lines", 50, 500)?,
                                           opt_str(a, "since")?, a.get("this_boot").and_then(Value::as_bool).unwrap_or(true))),
        "status" => {
            let active = state::active(None);
            data(json!({"model": if active == "mock" { None } else { state::model_for(&active) }, "active": active}))
        }
        "classify_network" => {
            let (verdict, reason) = netclass::classify(opt_str(a, "ssid")?, opt_str(a, "bssid")?, opt_str(a, "security")?);
            data(json!({"verdict": verdict, "reason": reason}))
        }
        "check_update" => {
            let u = Updater::system();
            if !u.pubkey.exists() {
                return Ok(data(json!({"configured": false})));
            }
            match u.check(None, false) {
                Ok(v) => data(v),
                Err(e) => json!({"ok": false, "status": "refused", "error": e.to_string()}),
            }
        }
        "incidents" => data(json!({"incidents": incident::latest(num("limit", 5, 100)?)})),
        "recall" => match memory::recall(opt(a, "query", &[], "")?, 5) {
            Ok(m) => data(json!({"matches": m})),
            Err(e) => json!({"ok": false, "status": "failed", "error": e}),
        },
        _ => return Err(format!("no read handler for {name}")),
    })
}

// --- operations with their own guard --------------------------------------------------------

fn ask_person(ctx: &Ctx, what: &str, why: &str, cls: &str, reason: &str) -> (bool, String) {
    let w = ctx.who();
    let shown = if reason.is_empty() { what.to_string() } else { format!("{what}\n\nIts reason, in its own words: {reason}") };
    let (ok, how) = approve::ask(&w.name, &shown, why, cls, ctx.cwd.as_deref(), Some(&w));
    audit::record(json!({"control": "agent-approval", "source": "mcp", "agent": w.name, "who": w.one_line(), "class": cls, "reason": why,
                         "what": sys::clip(what, 2000), "result": if ok { "approved" } else { "denied" }, "how": how}));
    (ok, how)
}

fn op(name: &str, a: &Value, ctx: &Ctx) -> Result<Value, String> {
    match name {
        "sudo_run" => elevation::sudo_run(a, ctx),
        "sudo_grant" => elevation::sudo_grant(a, ctx),
        "sudo_status" => elevation::sudo_status(a, ctx),
        "sudo_result" => elevation::sudo_result(a, ctx),
        "sudo_revoke" => elevation::sudo_revoke(a, ctx),
        "ask_permission" => elevation::ask_permission(a, ctx),
        "process_signal" => process_signal(a, ctx),
        "process_priority" => {
            let r = procs::set_priority(int(a, "pid")? as i32, int(a, "nice")?);
            audit::record(json!({"source": "mcp", "tool": "process_priority", "args": a,
                                 "result": if r["ok"] == true { "executed" } else { r["status"].as_str().unwrap_or("failed") }}));
            Ok(r)
        }
        "service_control" => service_control(a, ctx),
        _ => Err(format!("no handler for {name}")),
    }
}

fn process_signal(a: &Value, ctx: &Ctx) -> Result<Value, String> {
    let pid = int(a, "pid")? as i32;
    let sig = opt(a, "signal", &[], "TERM")?.to_uppercase();
    let sig = sig.strip_prefix("SIG").unwrap_or(&sig).to_string();
    let reason = sys::clip(opt(a, "reason", &[], "")?, 300);
    let base = json!({"source": "mcp", "tool": "process_signal", "pid": pid, "signal": sig});
    let rec = |extra: Value| audit::record(with(&base, extra));
    let (p, how) = match procs::check_signal(pid, &sig, std::process::id() as i32) {
        procs::Decision::Refuse(why) => {
            rec(json!({"result": "refuse", "why": why}));
            return Ok(json!({"ok": false, "status": "refuse", "error": why}));
        }
        procs::Decision::NeedsRoot { why, hint } => {
            rec(json!({"result": "needs_root", "why": why}));
            return Ok(json!({"ok": false, "status": "needs_root", "error": why, "hint": hint}));
        }
        procs::Decision::Allow(p) => (p, "allowed (your own process)".to_string()),
        procs::Decision::Ask { p, class, why } => {
            let what = format!("kill -{sig} {pid}   # {}: {}", p.name, sys::clip(&p.cmd, 300));
            let (ok, how) = ask_person(ctx, &what, &why, class, &reason);
            if !ok {
                rec(json!({"result": "denied", "how": how}));
                let hint = if how.contains("denied") { "The person said no — leave that process alone.".to_string() }
                           else { format!("Nobody could be asked ({how}) — leave that process alone.") };
                return Ok(json!({"ok": false, "status": "denied", "how": how, "why": why, "hint": hint}));
            }
            (p, how)
        }
    };
    match procs::send_signal(&p, &sig) {
        Ok(()) => {
            rec(json!({"result": "executed", "name": p.name, "how": how}));
            Ok(json!({"ok": true, "status": "sent", "pid": pid, "name": p.name, "signal": sig, "how": how}))
        }
        Err(e) => {
            rec(json!({"result": "failed", "error": e}));
            Ok(json!({"ok": false, "status": "failed", "error": e}))
        }
    }
}

fn service_control(a: &Value, ctx: &Ctx) -> Result<Value, String> {
    let unit = opt(a, "unit", &[], "")?;
    let action = opt(a, "action", osstate::SERVICE_ACTIONS, "")?;
    let scope = opt(a, "scope", &["user", "system"], "user")?;
    let base = json!({"source": "mcp", "tool": "service_control", "unit": unit, "action": action, "scope": scope});
    let rec = |result: &str| audit::record(with(&base, json!({"result": result})));
    match osstate::check_service(unit, action, scope) {
        osstate::ServiceDecision::Refuse(why) => { rec("refuse"); Ok(json!({"ok": false, "status": "refuse", "error": why})) }
        osstate::ServiceDecision::NeedsRoot { hint } => {
            rec("needs_root");
            Ok(json!({"ok": false, "status": "needs_root", "error": "system services need root", "hint": hint}))
        }
        d => {
            if let osstate::ServiceDecision::Ask { why, class } = d {
                let (ok, how) = ask_person(ctx, &format!("systemctl --user {action} {unit}"), &why, class,
                                           &sys::clip(opt(a, "reason", &[], "")?, 300));
                if !ok {
                    rec("denied");
                    return Ok(json!({"ok": false, "status": "denied", "how": how}));
                }
            }
            let r = osstate::control_service(unit, action);
            rec(if r["ok"] == true { "executed" } else { "failed" });
            Ok(r)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The road MCP and the agent loop take: autonomy full, for real.
    fn call(name: &str, args: Value) -> Value {
        execute(name, &args, &Call { apply: true, autonomy: "full", source: "test", ..Default::default() })
    }

    fn logged(tool: &str) -> Vec<Value> {
        std::fs::read_to_string(audit::log_path()).unwrap_or_default().lines()
            .filter_map(|l| serde_json::from_str(l).ok()).filter(|e: &Value| e["tool"] == tool).collect()
    }

    #[test]
    fn injected_targets_never_reach_the_executor() {
        for (name, args) in [("release_quarantine", json!({"target": "../../etc"})), ("quarantine", json!({"target": "."})),
                             ("vpn_up", json!({"target": "../../tmp/evil"})), ("block_ip", json!({"ip": "1.2.3.4; reboot"})), ("block_ip", json!({}))] {
            let r = call(name, args.clone());
            assert_eq!((&r["ok"], &r["status"]), (&json!(false), &json!("invalid")), "{name} {args}: {r}");
            assert!(logged(name).is_empty(), "nothing was decided, nothing ran");
        }
        assert_eq!(call("no_such_tool", json!({}))["error"], "unknown tool: no_such_tool");
    }

    #[test]
    fn a_denied_action_is_refused_whatever_the_autonomy_and_recorded() {
        let r = call("block_ip", json!({"ip": "127.0.0.1"}));
        assert_eq!((&r["ok"], &r["status"]), (&json!(false), &json!("denied")), "{r}");
        let e = logged("block_ip");
        assert_eq!((e.len(), &e[0]["result"], &e[0]["source"]), (1, &json!("denied"), &json!("test")));
    }

    #[test]
    fn autonomy_decides_what_runs_without_a_yes() {
        let args = json!({"target": "firefox"});
        let with = |autonomy: &str, confirm: Option<&dyn Fn(&Action, &Decision) -> bool>|
            execute("kill_quarantine", &args, &Call { autonomy, source: "test", confirm, ..Default::default() });
        assert_eq!(with("read", None)["status"], "read_only");
        assert_eq!(with("guarded", None)["status"], "needs_approval");
        assert_eq!(with("guarded", Some(&|_, _| false))["status"], "needs_approval");
        assert_eq!(with("guarded", Some(&|a, _| a.text("target") == "firefox"))["status"], "executed"); // (a dry run)
        assert_eq!(with("full", None)["status"], "executed");
        let results: Vec<Value> = logged("kill_quarantine").iter().map(|e| e["result"].clone()).collect();
        assert_eq!(results, ["needs_approval", "needs_approval", "executed", "executed"]);
    }

    #[test]
    fn a_failure_is_an_answer_and_on_record() {
        // a tunnel that isn't set up here: the executor refuses it
        let r = call("vpn_up", json!({"target": "no-such-tunnel"}));
        assert_eq!((&r["ok"], &r["status"]), (&json!(false), &json!("failed")), "{r}");
        assert_eq!(logged("vpn_up")[0]["result"], "failed");
    }
}
