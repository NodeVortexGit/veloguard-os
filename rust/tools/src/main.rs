//! veloguard-tools — VeloGuardOS's small system tools, one program under many
//! names: each tool is a link to it (veloguard-bar → veloguard-tools), as with
//! busybox, so an update brings one file. `veloguard-tools NAME …` works too.
//!
//! Static (musl): it runs whatever library versions the machine has, on x86_64
//! and aarch64 alike. What each tool does is at the top of its own file.
//! (c) VeloGuardOS — IVELINYTBG1
use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = veloguard_tools::arguments();
    let mut name = args.first().map(|a| veloguard_tools::base(a).to_string()).unwrap_or_default();
    if !args.is_empty() {
        args.remove(0);
    }
    if veloguard_tools::find(&name).is_none() && !args.is_empty() {
        name = args.remove(0);
    }
    if name == "--links" {
        print!("{}", veloguard_tools::links());
        return ExitCode::SUCCESS;
    }
    match veloguard_tools::find(&name) {
        Some(t) => ExitCode::from((t.run)(&args) as u8),
        None => {
            eprintln!("veloguard-tools NAME [ARGS…]");
            for t in veloguard_tools::tools() {
                eprintln!("  {:<31} {}", t.name, t.what);
            }
            ExitCode::from(2)
        }
    }
}
