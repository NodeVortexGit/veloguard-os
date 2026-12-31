//! veloguard-arm-offline-update as a program of its own: a polkit rule names it (lib.rs: Alone).
fn main() -> std::process::ExitCode { veloguard_tools::only(veloguard_tools::guard::arm_offline_update::main) }
