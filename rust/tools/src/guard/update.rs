//! veloguard-update check|status|apply|rollback|kernel… — the updater:
//! VeloGuard from its signed release, Arch underneath (pacman -Syu), and the
//! kernel, nobody's data touched. The same as `veloguard update`, which says
//! more about each (`veloguard update --help`).
//!
//! A development machine may follow a branch, or a checkout of its own,
//! unsigned — and has to say so:
//!   sudo veloguard-update apply --allow-unsigned [--branch main]
//!   sudo veloguard-update apply --source ~/src/veloguard-os
//! (or once, in /etc/veloguard/upgrade.conf: REPO_URL=, BRANCH=, ALLOW_UNSIGNED=yes)
use std::ffi::OsString;

use crate::cmd;

pub fn main(args: &[String]) -> i32 {
    let theirs = std::env::args_os().skip(std::env::args_os().count() - args.len());
    let guard = [super::sibling("veloguard").into(), OsString::from("update")];
    cmd::exec(&guard.into_iter().chain(theirs).collect::<Vec<_>>())
}
