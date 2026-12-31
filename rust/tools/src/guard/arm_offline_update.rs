//! veloguard-arm-offline-update — the one fixed entry point for "install the
//! staged kernel update on the next restart". Runs as root through pkexec; the
//! polkit rule 49-veloguard-offline-update.rules lets the person at the machine
//! do it without a password, which is safe because it takes no arguments at all.
use crate::cmd;

pub fn main(_: &[String]) -> i32 { cmd::exec(&[&super::sibling("veloguard-update"), "kernel", "--arm"]) }
