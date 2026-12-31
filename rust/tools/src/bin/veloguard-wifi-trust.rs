//! veloguard-wifi-trust as a program of its own: a polkit rule names it (lib.rs: Alone).
fn main() -> std::process::ExitCode { veloguard_tools::only(veloguard_tools::guard::wifi_trust::main) }
