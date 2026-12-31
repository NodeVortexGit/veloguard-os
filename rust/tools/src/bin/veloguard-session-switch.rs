//! A program of its own: a polkit rule names it (49-veloguard-session-switch.rules).
fn main() -> std::process::ExitCode { veloguard_tools::only(veloguard_tools::session::switch::main) }
