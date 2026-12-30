//! veloguard-hook — asked by an agent before every tool call: src/hook.rs.
fn main() {
    std::process::exit(veloguard::hook::main());
}
