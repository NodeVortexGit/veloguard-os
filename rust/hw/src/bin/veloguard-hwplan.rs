//! veloguard-hwplan — which driver and firmware packages this machine needs.
//!
//!   veloguard-hwplan                 a readable summary (what stays, what goes, why)
//!   veloguard-hwplan --json          the whole plan, for the installer and scripts
//!   veloguard-hwplan --drop          the packages it can drop, one per line
//!   veloguard-hwplan --add           the packages to add: driver packages a rule
//!                                    wants, firmware a device here needs but nothing
//!                                    installed holds (from the firmware index)
//!   veloguard-hwplan --write-index   the firmware index of this system's packages
//!                                    (the ISO build writes it from the full disc)
//!
//!   --root DIR      the system whose packages are planned (default /): its
//!                   pacman database, its /usr/lib/modules and its rules
//!   --sys DIR --proc DIR   where the hardware is read (default /sys, /proc)
//!   --kernel VER    the kernel whose modules decide (default: the running one)
//!   --rules FILE    default DIR/usr/share/veloguard/hardware/plan.toml
//!   --index FILE    default DIR/usr/share/veloguard/hardware/firmware-index.tsv
//!
//! Read-only: it changes nothing. The installer drops what --drop lists from
//! the new system; `veloguard-hardware` re-plans when the machine changes.
//! (c) VeloGuardOS — IVELINYTBG1

use std::path::PathBuf;
use std::process::ExitCode;

use veloguard_hw::{kmod, pacdb, plan, probe};

fn usage() -> ExitCode {
    eprintln!("usage: veloguard-hwplan [--json|--drop|--add] [--root DIR] [--sys DIR] [--proc DIR] [--kernel VER] [--rules FILE]");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    // a reader that goes away (`… | head -1`) ends us quietly, as for any tool
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        if p.payload().downcast_ref::<String>().is_some_and(|m| m.starts_with("failed printing to std")) { std::process::exit(141); }
        usual(p);
    }));
    let mut args = std::env::args().skip(1);
    let (mut mode, mut root, mut kver, mut rules_path) = ("human".to_string(), PathBuf::from("/"), None, None);
    let mut index_path: Option<PathBuf> = None;
    let mut roots = probe::Roots::default();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--json" | "--drop" | "--add" | "--human" | "--write-index" => mode = a.trim_start_matches("--").to_string(),
            "--index" => index_path = args.next().map(PathBuf::from),
            "--root" => root = args.next().map(PathBuf::from).unwrap_or(root),
            "--sys" => roots.sys = args.next().map(PathBuf::from).unwrap_or(roots.sys),
            "--proc" => roots.proc_ = args.next().map(PathBuf::from).unwrap_or(roots.proc_),
            "--kernel" => kver = args.next(),
            "--rules" => rules_path = args.next().map(PathBuf::from),
            "-h" | "--help" => {
                println!("{}", include_str!("veloguard-hwplan.rs").lines().take(22).map(|l| l.trim_start_matches("//!").trim_start_matches(' ')).collect::<Vec<_>>().join("\n"));
                return ExitCode::SUCCESS;
            }
            _ => return usage(),
        }
    }
    if let Ok(v) = std::env::var("VELOGUARD_HW_VIRT") {
        roots.virt = Some(v); // tests, and a probe of a machine described elsewhere
    }
    if mode == "write-index" {
        return match pacdb::Db::load(&root) {
            Ok(db) => {
                print!("{}", plan::write_index(&db));
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("veloguard-hwplan: no pacman database under {}: {e}", root.display());
                ExitCode::from(1)
            }
        };
    }
    let kver = kver.unwrap_or_else(|| kmod::running_kver(&roots.proc_));
    let index_path = index_path.unwrap_or_else(|| root.join("usr/share/veloguard/hardware/firmware-index.tsv"));
    let index = std::fs::read_to_string(&index_path).map(|t| plan::read_index(&t)).unwrap_or_default();
    let rules_path = rules_path.unwrap_or_else(|| root.join("usr/share/veloguard/hardware/plan.toml"));
    let rules: plan::Rules = match std::fs::read_to_string(&rules_path) {
        Ok(t) => match toml::from_str(&t) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("veloguard-hwplan: {}: {e}", rules_path.display());
                return ExitCode::from(1);
            }
        },
        Err(e) => {
            eprintln!("veloguard-hwplan: {}: {e}", rules_path.display());
            return ExitCode::from(1);
        }
    };
    let idx = match kmod::Index::load(&root, &kver) {
        Ok(i) => i,
        Err(e) => {
            eprintln!("veloguard-hwplan: no module index for kernel {kver} under {}: {e}", root.display());
            return ExitCode::from(1);
        }
    };
    let db = match pacdb::Db::load(&root) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("veloguard-hwplan: no pacman database under {}: {e}", root.display());
            return ExitCode::from(1);
        }
    };
    let facts = probe::facts(&roots);
    let devs = probe::devices(&roots);
    let p = plan::make_with_index(&facts, &devs, &idx, &db, &rules, &index);
    match mode.as_str() {
        "json" => println!("{}", serde_json::to_string_pretty(&p).unwrap()),
        "drop" => p.drop.keys().for_each(|k| println!("{k}")),
        "add" => p.add.keys().for_each(|k| println!("{k}")),
        _ => {
            let on: Vec<&str> = p.facts.iter().filter(|(_, v)| **v).map(|(k, _)| k.as_str()).collect();
            println!("machine : {} (cpu {}, virt {}), kernel {}", p.chassis, p.cpu, p.virt, p.kernel);
            println!("has     : {}", on.join(" "));
            println!("drivers : {} devices bound, {} modules", p.devices.len(), p.modules.len());
            println!("keep    :");
            for (k, why) in &p.keep {
                println!("  {k:<28} {why}");
            }
            println!("drop    : ({} MiB)", p.drop_bytes / 1024 / 1024);
            for (k, why) in &p.drop {
                println!("  {k:<28} {why}");
            }
            if !p.add.is_empty() {
                println!("add     :");
                for (k, why) in &p.add {
                    println!("  {k:<28} {why}");
                }
            }
        }
    }
    ExitCode::SUCCESS
}
