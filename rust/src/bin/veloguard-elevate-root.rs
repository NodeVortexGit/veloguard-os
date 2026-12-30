//! veloguard-elevate-root — the root half of an agent's `sudo`: src/elevate.rs.
//! polkit lets pkexec start exactly this path (49-veloguard-elevate.rules).
fn main() {
    std::process::exit(veloguard::elevate::main());
}
