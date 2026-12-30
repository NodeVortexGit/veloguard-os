//! `veloguard update` — VeloGuard (its signed release, from its repository), the
//! system under it (pacman -Syu) and the kernel. updater.rs does the work; this
//! says what's new, asks, and does it in order.

use crate::cli::{Args, said_yes};
use crate::updater::{Fault, Release, Updater, Wanted};
use crate::{audit, cmdguard, sys};
use serde_json::{Value, json};
use std::io::IsTerminal;

const USAGE: &str = "\
veloguard-update — VeloGuard (its signed release), the system (pacman -Syu), the kernel
  veloguard-update check [--json]       what's new; read-only, safe to poll
  veloguard-update status               which VeloGuard this system runs, the last update
  sudo veloguard-update apply           what's new, then asks (--apply --yes: no questions)
       [--domain all|system|veloguard|kernel] [--build]
       [--allow-unsigned [--branch B] | --source DIR] [--allow-downgrade]
  sudo veloguard-update rollback        put back the files the last VeloGuard update changed
  veloguard-update kernel [--pending | --arm | --disarm | --apply]

A development machine may follow a branch, or a checkout of its own, unsigned — and
has to say so (or once, in /etc/veloguard/upgrade.conf: REPO_URL=, BRANCH=, ALLOW_UNSIGNED=yes).";

fn rec(sub: &str, extra: Value) {
    let mut e = json!({"control": "update", "sub": sub});
    for (k, v) in extra.as_object().cloned().unwrap_or_default() { e[k] = v; }
    audit::record(e);
}

pub fn main(rest: &[String]) -> i32 { run(&Updater::system(), rest, std::io::stdin().is_terminal()) }

/// `person`: there's a terminal to ask at.
pub fn run(u: &Updater, rest: &[String], person: bool) -> i32 {
    if rest.iter().any(|a| a == "-h" || a == "--help") || rest.first().is_some_and(|a| a == "help") { println!("{USAGE}"); return 0; }
    let a = match Args::parse("update check | status | apply | rollback | kernel   (veloguard update --help)", rest,
                              &["--json", "--apply", "--yes", "-y", "--build", "--allow-unsigned", "--allow-downgrade", "--pending", "--arm", "--disarm"],
                              &["--domain", "--branch", "--source"], false) { Ok(a) => a, Err(code) => return code };
    let domain = a.get("--domain").unwrap_or("all");
    if !["all", "system", "veloguard", "kernel"].contains(&domain) {
        eprintln!("veloguard update: unknown domain {domain} (all | system | veloguard | kernel)");
        return 2;
    }
    let sub = a.rest.first().map_or("check", String::as_str);
    let done = match sub {
        "check" => check(u, a.on("--json")),
        "status" => { println!("{}", u.status()); Ok(0) }
        "rollback" | "apply" if !u.as_root => {
            eprintln!("veloguard update {sub}: run as root (sudo veloguard-update {sub}) — it changes the system");
            Ok(1)
        }
        "rollback" => u.lock().and_then(|_held| u.rollback()).map(|t| { println!("{t}"); rec(sub, json!({"result": "ok"})); 0 }),
        "apply" => {
            let w = Wanted { allow_unsigned: a.on("--allow-unsigned"), branch: a.get("--branch").map(str::to_string),
                             source: a.get("--source").map(cmdguard::expanduser), allow_downgrade: a.on("--allow-downgrade"), ..Default::default() };
            apply(u, domain, &w, a.on("--apply"), a.on("--yes") || a.on("-y"), a.on("--build"), person)
        }
        "kernel" => kernel(u, &a),
        _ => { eprintln!("unknown update subcommand {sub} (check | status | apply | rollback | kernel)"); Ok(2) }
    };
    done.unwrap_or_else(|e| {
        eprintln!("update refused (fail-closed): {e}");
        rec(sub, json!({"result": "refused", "error": e.to_string()}));
        1
    })
}

fn check(u: &Updater, as_json: bool) -> Result<i32, Fault> {
    if !u.pubkey.exists() {
        println!("updater: not configured yet — add your release key to veloguard/keys/veloguard-release.pem and set VELOGUARD_UPDATE_URL \
                  (see keys/SIGNING.md). Nothing to do.");
        rec("check", json!({"result": "not_configured"}));
        return Ok(0);
    }
    let r = u.check(None, u.as_root)?;
    if as_json { println!("{r}"); } else {
        println!("signature: verified ✓   (root of trust: keys/veloguard-release.pem)");
        for dom in ["veloguard", "kernel", "system"] {
            let Some(d) = r["domains"].get(dom) else { continue };
            let t = |k: &str| d[k].as_str().unwrap_or("?");
            match d["update_available"].as_bool() {
                None => println!("  {dom:<9} ? — {}", d["error"].as_str().unwrap_or("unknown")),
                Some(new) => println!("  {dom:<9} {}   [{}]{}",
                                      if d.get("packages").is_some() { t("latest").to_string() } else { format!("{} → {}", t("current"), t("latest")) },
                                      if new { "UPDATE" } else { "up to date" }, d["note"].as_str().map(|n| format!("  ({n})")).unwrap_or_default()),
            }
        }
    }
    rec("check", json!({"result": "ok"}));
    Ok(0)
}

/// The prebuilt kernel, put in place at a restart the person confirms.
fn kernel(u: &Updater, a: &Args) -> Result<i32, Fault> {
    if a.on("--pending") { // read-only, no key needed
        println!("{}", u.kernel_pending().and_then(|p| p["version"].as_str().map(str::to_string)).unwrap_or("none".into()));
        return Ok(0);
    }
    for (flag, what) in [("--arm", "kernel-arm"), ("--disarm", "kernel-disarm")] {
        if a.on(flag) {
            println!("{}", if flag == "--arm" { u.arm()? } else { u.disarm()? });
            rec(what, json!({"result": "ok"}));
            return Ok(0);
        }
    }
    if !u.pubkey.exists() {
        println!("updater: not configured (no release key) — see keys/SIGNING.md");
        rec("kernel-stage", json!({"result": "not_configured"}));
        return Ok(0);
    }
    let go = a.on("--apply");
    println!("{}", u.stage_kernel(None, !go)?);
    if !go { println!("\n(preview only — add --apply to download + stage for reboot)"); }
    rec("kernel-stage", json!({"apply": go, "result": if go { "executed" } else { "preview" }}));
    Ok(0)
}

/// What's new, consent, then in order: the system's packages (a new VeloGuard may
/// need them; an -Syu that fails leaves VeloGuard's files as they are), VeloGuard,
/// the kernel. A stream with nothing to offer is skipped.
fn apply(u: &Updater, domain: &str, w: &Wanted, go: bool, yes: bool, build: bool, person: bool) -> Result<i32, Fault> {
    struct Tidy<'a>(&'a Updater);
    impl Drop for Tidy<'_> { fn drop(&mut self) { self.0.cleanup(); } }
    let _held = u.lock()?;
    let _tidy = Tidy(u);
    let unsigned = w.allow_unsigned || w.source.is_some();
    let mut rc = 0;

    // 1. the release: VeloGuard's files, and its own packages for the -Syu
    let mut rel: Option<Release> = None;
    if domain != "kernel" {
        match u.fetch_release(w) {
            Ok(r) => rel = Some(r),
            Err(Fault::NotOffered(e)) => {
                println!("veloguard: nothing to install — {e}");
                if !unsigned { println!("  (a development machine may follow a branch instead: --allow-unsigned [--branch main])"); }
            }
            Err(e) if domain == "veloguard" => return Err(e),
            Err(e) => { eprintln!("veloguard: refused — {e}"); rc = 1; }
        }
    }
    if let Some(r) = &rel {
        let from = sys::head(&r.installed, 12);
        println!("veloguard: {} → {}  ({})", if from.is_empty() { "as installed" } else { from }, sys::head(&r.commit, 12), r.how);
        for n in &r.notes { println!("  ! {n}"); }
        for l in r.log.iter().take(25) { println!("    {l}"); }
        if r.log.len() > 25 { println!("    … and {} more", r.log.len() - 25); }
    }
    let kernel = |dry: bool| if build { u.build_kernel(dry) } else { u.stage_kernel(None, dry) };

    // 2. what each would do
    let mut streams = Vec::new();
    for s in ["system", "veloguard", "kernel"] {
        if ![s, "all"].contains(&domain) || (s == "veloguard" && rel.is_none()) { continue; }
        let would = match (s, &rel) {
            ("system", r) => u.upgrade_system(r.as_ref(), false, true).map(|t| (t, true)),
            ("veloguard", Some(r)) => u.apply_veloguard(r, true).map(|t| (t, !r.current)),
            _ if !u.pubkey.exists() => Err(Fault::NotOffered("no release key pinned yet (keys/SIGNING.md)".into())),
            _ => kernel(true).map(|t| (format!("kernel: {t}"), t.starts_with("[dry-run]"))), // else: already there, or nothing newer
        };
        match would {
            Ok((said, new)) => { println!("{said}"); if new { streams.push(s); } }
            Err(Fault::NotOffered(e)) => println!("{s}: nothing to install — {e}"),
            Err(e) if domain == s => return Err(e),
            Err(e) => { eprintln!("{s}: refused — {e}"); rc = 1; }
        }
    }

    // 3. consent
    if streams.is_empty() { println!("nothing to do"); return Ok(rc); }
    let commit = rel.as_ref().map(|r| r.commit.clone());
    let done = |did: &[&str], result: &str, error: Option<String>| {
        let mut e = json!({"domain": domain, "streams": did, "commit": commit, "unsigned": unsigned, "build": build, "result": result});
        if let Some(x) = error { e["error"] = x.into(); }
        rec("apply", e);
    };
    if !go && !person {
        println!("\n(preview only — add --apply to do it)");
        done(&streams, "preview", None);
        return Ok(rc);
    }
    if !yes {
        if !person { eprintln!("nobody to ask (not a terminal) — add --yes to go ahead without asking"); return Ok(2); }
        let what: Vec<&str> = streams.iter().map(|s| match *s {
            "system" => "the system (pacman -Syu)",
            "veloguard" => "VeloGuard",
            _ => "the kernel (installed at a restart you confirm)",
        }).collect();
        eprint!("\nUpdate {}? [y/N] ", match what.split_last() {
            Some((last, first)) if !first.is_empty() => format!("{} and {last}", first.join(", ")),
            _ => what.concat(),
        });
        if !said_yes() { println!("nothing was changed"); return Ok(rc); }
    }

    // 4. do it
    let mut did = Vec::new();
    for s in streams {
        let r = match (s, &rel) {
            ("system", r) => u.upgrade_system(r.as_ref(), yes, false),
            ("veloguard", Some(r)) => u.apply_veloguard(r, false),
            _ => kernel(false).map(|t| format!("kernel: {t}")),
        };
        match r {
            Ok(t) => { println!("{t}"); did.push(s); }
            Err(e) if s == "kernel" => { eprintln!("kernel: refused — {e}"); rc = 1; }
            Err(e) if s == "system" => { eprintln!("system: {e}"); done(&did, "failed", Some(e.to_string())); return Ok(1); }
            Err(e) => return Err(e),
        }
    }
    done(&did, "executed", None);
    Ok(rc)
}
