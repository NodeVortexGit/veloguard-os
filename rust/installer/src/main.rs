//! veloguard-installer — VeloGuardOS from the live disc onto a disk, offline,
//! in under a minute on an SSD.
//!
//!   veloguard-installer disks [--json]        the disks it can install to (and why not the others)
//!   veloguard-installer plan                  what this machine's installation leaves out
//!   veloguard-installer install --config FILE|- [--events] [--log FILE]
//!                                             install (root). '-' reads the JSON on stdin —
//!                                             how the GUI hands it over: it holds passwords
//!
//! The whole chosen disk is erased (the config must name it twice: `disk`
//! and `erase_confirm`). Manual partitioning, dual boot and LVM are the
//! advanced installer's (Calamares, on the disc as "Install (advanced)").
//! (c) VeloGuardOS — IVELINYTBG1

mod config;
mod disk;
mod install;
mod sh;

use std::io::Read;
use std::process::ExitCode;

fn usage() -> ExitCode {
    eprintln!("usage: veloguard-installer disks [--json] | plan | install --config FILE|- [--events] [--log FILE]");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first() else { return usage() };
    let flag = |f: &str| args.iter().any(|a| a == f);
    let value = |f: &str| args.iter().position(|a| a == f).and_then(|i| args.get(i + 1)).cloned();
    match cmd.as_str() {
        "disks" => {
            let r = sh::Runner::new(false, None);
            match disk::list(&r) {
                Ok(d) if flag("--json") => println!("{}", serde_json::to_string_pretty(&d).unwrap()),
                Ok(d) => {
                    for x in d {
                        println!("{:<16} {:>6} GB  {:<28} {}", x.path, x.size / 1_000_000_000, x.model,
                            x.unusable.map(|u| format!("— {u}")).unwrap_or_else(|| "ok".into()));
                    }
                }
                Err(e) => {
                    eprintln!("veloguard-installer: {e}");
                    return ExitCode::from(1);
                }
            }
        }
        "plan" => {
            let r = sh::Runner::new(false, None);
            match install::removal_set(&r) {
                Ok((pkgs, notes)) => {
                    for n in notes {
                        println!("{n}");
                    }
                    let files = install::excluded_files(&r, &pkgs).unwrap_or_default();
                    println!("left out of the new system: {} packages, {} files", pkgs.len(), files.len());
                    for p in pkgs {
                        println!("  {p}");
                    }
                }
                Err(e) => {
                    eprintln!("veloguard-installer: {e}");
                    return ExitCode::from(1);
                }
            }
        }
        "install" => {
            let Some(src) = value("--config") else { return usage() };
            let mut text = String::new();
            let read = if src == "-" { std::io::stdin().read_to_string(&mut text).map(|_| ()) } else {
                std::fs::read_to_string(&src).map(|t| text = t)
            };
            if let Err(e) = read {
                eprintln!("veloguard-installer: {src}: {e}");
                return ExitCode::from(1);
            }
            let cfg: config::Config = match serde_json::from_str(&text) {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("veloguard-installer: the config: {e}");
                    return ExitCode::from(2);
                }
            };
            let log = value("--log").unwrap_or_else(|| "/var/log/veloguard-installer.log".into());
            let r = sh::Runner::new(flag("--events"), Some(std::path::Path::new(&log)));
            match install::install(&cfg, &r) {
                Ok(s) => {
                    if !r.events {
                        eprintln!("\nVeloGuardOS is installed — {:.1} s. Steps:", s.total);
                        for (id, secs) in s.steps {
                            eprintln!("  {id:<12} {secs:6.1} s");
                        }
                        eprintln!("Remove the disc and restart. The first boot with a network finishes the rest\n(AI agents, default apps, sandbox images) in the background.");
                    }
                }
                Err(e) => {
                    r.event("failed", serde_json::json!({ "error": e }));
                    if !r.events {
                        eprintln!("\nThe installation stopped: {e}\nNothing is left mounted. The log: {log}");
                    }
                    return ExitCode::from(1);
                }
            }
        }
        "-h" | "--help" => {
            println!("{}", include_str!("main.rs").lines().take(15).map(|l| l.trim_start_matches("//!").trim_start_matches(' ')).collect::<Vec<_>>().join("\n"));
        }
        _ => return usage(),
    }
    ExitCode::SUCCESS
}
