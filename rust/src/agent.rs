//! Autonomous agent loop — give a brain a goal, it drives the guard's tools.
//!
//! The loop asks the active brain for ONE JSON tool call at a time, runs it
//! through the ONE guarded path (dispatch::execute) at the chosen autonomy,
//! feeds the result back, and repeats until the brain says it's done. Same
//! registry, same guard, same audit as the CLI and MCP — there is no back door,
//! and a remote or weak brain still can't act on an IP the person never named
//! or get past a policy DENY.

use crate::ai::{self, Brain};
use crate::dispatch::{self, Call};
use crate::{owner_prompt, state, tools};
use serde_json::{Value, json};
use std::collections::BTreeSet;

const SYSTEM: &str = "You are VeloGuard's autonomous operator for this machine. Achieve the user's goal by calling the provided tools. \
The guard enforces policy: if a tool is denied or needs approval, adapt or explain — never try to bypass it. Prefer the \
least-destructive action. When the goal is met, stop and summarize what you did.";

const PROTOCOL: &str = "Each turn reply with ONLY one JSON object and no prose. To act: {\"tool\": <tool name>, \"args\": {...}}. When \
the goal is achieved: {\"done\": true, \"summary\": <what you did>}. Never invent an IP or target the user did not provide.";

pub struct Outcome {
    pub last: String,
    /// {"tool", "args", "result"} per step
    pub steps: Vec<Value>,
}

pub fn run(goal: &str, provider: &str, autonomy: &str, apply: bool, max_steps: usize) -> Outcome {
    let stop = |last: String| Outcome { last, steps: vec![] };
    match provider {
        "mock" => return stop("mock can't drive the agent loop — pick a reasoning brain: veloguard use claude|ollama".into()),
        "snn" => return stop("the SNN brain's planner isn't integrated yet — it returns with the model code (rust/src/ai.rs) and drives \
                              the same guarded tool path.".into()),
        _ => {}
    }
    let brain = match ai::get(provider, &state::config_for(provider)) {
        Ok(b) => b,
        Err(e) => return stop(format!("cannot start the {provider} agent: {e}")),
    };
    drive(goal, brain.as_ref(), max_steps, |name, args| {
        dispatch::execute(name, args, &Call { apply, autonomy, source: "agent", ..Default::default() })
    })
}

fn drive(goal: &str, brain: &dyn Brain, max_steps: usize, mut exec: impl FnMut(&str, &Value) -> Value) -> Outcome {
    let lines: Vec<String> = tools::all().iter().map(|t| {
        let args: Vec<&str> = t.schema["properties"].as_object().map(|p| p.keys().map(String::as_str).collect()).unwrap_or_default();
        format!("- {}({}): {}", t.name, args.join(", "), t.description)
    }).collect();
    // your standing instructions ride along, after the protocol (it wins)
    let system = owner_prompt::with_owner(&format!("{SYSTEM}\n\nAvailable tools:\n{}\n\n{PROTOCOL}", lines.join("\n")));
    let mut talk = format!("GOAL: {goal}\n\nReply with the first tool call as JSON.");
    // block_ip/unblock_ip may only target an address that is in the goal, word for word
    let named: BTreeSet<&str> = ai::ip_re().find_iter(goal).map(|m| m.as_str()).collect();
    let mut steps: Vec<Value> = Vec::new();
    for _ in 0..max_steps {
        let reply = match brain.complete(&system, &talk, 400) {
            Ok(r) => r,
            Err(e) => return Outcome { last: format!("agent stopped: {e}"), steps },
        };
        let msg = ai::json_object(&reply).unwrap_or_else(|| json!({"done": true, "summary": reply.trim()}));
        let tool = msg.get("tool").and_then(Value::as_str).unwrap_or("").to_string();
        if msg.get("done").is_some_and(|d| d != &Value::Bool(false) && !d.is_null()) || tool.is_empty() || tool == "done" {
            let last = msg.get("summary").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(reply.trim()).to_string();
            return Outcome { last, steps };
        }
        let args = msg.get("args").filter(|a| a.is_object()).cloned().unwrap_or_else(|| json!({}));
        let ip = args.get("ip").and_then(Value::as_str).unwrap_or("");
        let res = if ["block_ip", "unblock_ip"].contains(&tool.as_str()) && !ip.is_empty() && !named.contains(ip) {
            json!({"ok": false, "status": "rejected", "reason": format!("refusing {tool} on {ip}: not named in the goal")})
        } else {
            exec(&tool, &args)
        };
        talk += &format!("\n\nTOOL {tool}({args}) -> {}\n\nNext tool call as JSON, or {{\"done\": true, \"summary\": ...}} if the goal is met.",
                         ai::sanitize(&res.to_string(), 800));
        steps.push(json!({"tool": tool, "args": args, "result": res}));
    }
    Outcome { last: "reached the step limit without an explicit finish.".into(), steps }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actions::Action;
    use std::cell::RefCell;

    struct Script(RefCell<Vec<&'static str>>, RefCell<Vec<String>>);
    impl Brain for Script {
        fn parse(&self, _: &str) -> Result<Action, String> { Err("no".into()) }
        fn complete(&self, _: &str, u: &str, _: u32) -> Result<String, String> {
            self.1.borrow_mut().push(u.into());
            let mut s = self.0.borrow_mut();
            if s.is_empty() { Err("out of lines".into()) } else { Ok(s.remove(0).into()) }
        }
    }

    #[test]
    fn it_acts_only_on_addresses_in_the_goal_and_stops_when_done() {
        let b = Script(RefCell::new(vec!["{\"tool\": \"block_ip\", \"args\": {\"ip\": \"8.8.8.8\"}}",
                                         "```json\n{\"tool\": \"block_ip\", \"args\": {\"ip\": \"203.0.113.5\"}}\n```",
                                         "{\"done\": true, \"summary\": \"blocked it\"}"]), RefCell::default());
        let mut ran = Vec::new();
        let r = drive("block 203.0.113.5", &b, 8, |n, a| { ran.push((n.to_string(), a.clone())); json!({"ok": true, "status": "executed"}) });
        assert_eq!(ran, [("block_ip".to_string(), json!({"ip": "203.0.113.5"}))]);
        assert_eq!((r.last.as_str(), r.steps.len(), r.steps[0]["result"]["status"].as_str()), ("blocked it", 2, Some("rejected")));
        assert!(b.1.borrow()[1].contains("not named in the goal"));
    }

    #[test]
    fn it_ends_whatever_the_brain_does() {
        let b = Script(RefCell::new(vec!["just talking"]), RefCell::default());
        assert_eq!(drive("x", &b, 8, |_, _| json!({})).last, "just talking");
        let b = Script(RefCell::new(vec!["{\"tool\": \"status\"}"; 3]), RefCell::default());
        assert!(drive("x", &b, 2, |_, _| json!({"ok": true})).last.contains("step limit"));
        let b = Script(RefCell::new(vec![]), RefCell::default());
        assert_eq!(drive("x", &b, 2, |_, _| json!({})).last, "agent stopped: out of lines");
    }
}
