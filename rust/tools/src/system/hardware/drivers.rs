//! veloguard-hardware drivers [--offline] — what this machine's hardware plan
//! adds (veloguard-hwplan --add): driver packages a rule wants and firmware a
//! device needs that no installed package holds. From the disc's driver depot (a
//! signed local repo) when it has them, else (not with --offline) the network.
//! Exit 1 when something couldn't be added.
use std::os::unix::fs::PermissionsExt;

use super::pkg;
use crate::{cmd, files, util};

pub fn main(args: &[String]) -> i32 {
    let hwplan = util::which("veloguard-hwplan").map_or("/opt/veloguard/bin/veloguard-hwplan".into(), |p| p.to_string_lossy().into_owned());
    let depot = cmd::env_or("VELOGUARD_DRIVER_DEPOT", "/opt/veloguard/drivers");
    if !std::fs::metadata(&hwplan).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
        println!("drivers: no veloguard-hwplan — skipping");
        return 0;
    }
    let added = cmd::out(&[&hwplan, "--add"]);
    let mut left: Vec<&str> = added.lines().collect();
    if left.is_empty() {
        println!("drivers: nothing to add");
        return 0;
    }
    println!("drivers: the plan adds: {}", left.join(" "));
    if std::path::Path::new(&depot).join("veloguard-drivers.db").is_file()
        && let Err(e) = from_depot(&depot, &mut left)
    {
        eprintln!("drivers: {e}");
    }
    if left.is_empty() {
        return 0;
    }
    if args.first().is_some_and(|a| a == "--offline") {
        println!("drivers: left for the first online boot: {}", left.join(" "));
        return 0;
    }
    println!("drivers: from the network: {}", left.join(" "));
    i32::from(!pkg::add(&left))
}

/// pacman with the depot as a repo of its own, signatures required (Arch's keys);
/// what it installed leaves `left`.
fn from_depot(depot: &str, left: &mut Vec<&str>) -> std::io::Result<()> {
    let conf = files::Temp::file(std::env::temp_dir(), "tmp.")?;
    std::fs::write(conf.path(), depot_conf(&files::read("/etc/pacman.conf"), depot))?;
    let conf = conf.path().to_string_lossy();
    let listed = cmd::out(&["pacman", "--config", &conf, "-Sl", "veloguard-drivers"]);
    let there: Vec<&str> = listed.lines().map(|l| l.split_whitespace().nth(1).unwrap_or("")).collect();
    let have: Vec<&str> = left.iter().copied().filter(|p| there.contains(p)).collect();
    if have.is_empty() {
        return Ok(());
    }
    println!("drivers: from the depot: {}", have.join(" "));
    // -Sy on this config refreshes only the depot's own database
    if cmd::run(&[&["pacman", "--config", &conf, "-Sy", "--noconfirm", "--needed"], &have[..]].concat()) == 0 {
        left.retain(|p| !have.contains(p));
    } else {
        eprintln!("drivers: the depot install failed");
    }
    Ok(())
}

/// The system's [options] and the depot.
fn depot_conf(system: &str, depot: &str) -> String {
    let (mut options, mut inside) = (Vec::new(), false);
    for line in system.lines() {
        if inside {
            options.push(line);
            inside = !line.starts_with('[');
        } else if line.starts_with("[options]") {
            options.push(line);
            inside = true;
        }
    }
    if !inside { options.pop(); } // the next section's header
    let options: String = options.iter().flat_map(|l| [l, "\n"]).collect();
    format!("{options}\n[veloguard-drivers]\nSigLevel = Required DatabaseOptional\nServer = file://{depot}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_depot_keeps_the_systems_options() {
        let conf = depot_conf("#x\n[options]\nA\n\n[core]\nInclude = m\n", "/d");
        assert_eq!(conf, "[options]\nA\n\n\n[veloguard-drivers]\nSigLevel = Required DatabaseOptional\nServer = file:///d\n");
        assert!(depot_conf("[options]\nA\nB", "/d").starts_with("[options]\nA\nB\n\n[veloguard"));
    }
}
