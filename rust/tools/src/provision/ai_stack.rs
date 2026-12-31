//! veloguard-install-ai-stack — the "fully local" path: Ollama, the right GPU
//! acceleration for this machine (CUDA only on NVIDIA), then the setup screen.
//!   sudo install-ai-stack.sh
use std::io::IsTerminal;

use super::{Step, check, hush, must, pipe, say, warn};
use crate::cmd;

/// From lspci's lines: what decides the acceleration story.
fn gpu(lspci: &str) -> &'static str {
    let all = lspci.to_lowercase();
    if all.contains("nvidia") { "nvidia" } else if all.contains("amd/ati") || all.contains("radeon") { "amd" } else { "cpu" }
}

/// CUDA is NVIDIA-only userspace (the kernel only loads the module); Ollama
/// uses it by itself once it is there.
fn acceleration(gpu: &str) {
    match gpu {
        "nvidia" => {
            say("NVIDIA GPU detected → installing proprietary driver + CUDA runtime");
            if cmd::have("dnf") {
                if cmd::run(&["dnf", "install", "-y", "akmod-nvidia", "xorg-x11-drv-nvidia-cuda"]) != 0 {
                    warn("enable RPM Fusion first: see provision/README.md");
                }
            } else if cmd::have("apt-get") {
                if cmd::run(&["apt-get", "update"]) != 0 || cmd::run(&["apt-get", "install", "-y", "nvidia-driver-cuda", "nvidia-cuda-toolkit"]) != 0 {
                    warn("add NVIDIA's CUDA apt repo first: see provision/README.md");
                }
            } else {
                warn("unknown distro — install the NVIDIA driver + CUDA toolkit manually");
            }
            if !cmd::have("nvidia-smi") || cmd::run(&["nvidia-smi", "-L"]) != 0 { warn("reboot may be required for the kernel module to load"); }
        }
        "amd" => say("AMD GPU detected → Ollama will use ROCm/Vulkan (no CUDA needed)"),
        _ => {
            warn("No discrete NVIDIA/AMD GPU found (e.g. Intel iGPU or VM).");
            warn("Ollama will run on CPU. CUDA is NOT installed — it would do nothing here.");
        }
    }
}

fn ollama() -> Step {
    if cmd::have("ollama") {
        let version = cmd::out(&["ollama", "--version"]);
        say(&format!("Ollama already installed ({})", version.lines().last().unwrap_or("")));
    } else {
        say("Installing Ollama");
        let (curl, sh) = pipe(&["curl", "-fsSL", "https://ollama.com/install.sh"], &["sh"]);
        check(if sh != 0 { sh } else { curl })?;
    }
    // on a systemd image: preinstalled and always connected
    if cmd::have("systemctl") && hush(&["systemctl", "enable", "--now", "ollama"]) != 0 { warn("start ollama manually: 'ollama serve &'"); }
    Ok(())
}

pub fn main(_: &[String]) -> Step {
    let gpu = gpu(&cmd::out(&["lspci"]));
    say(&format!("GPU class: {gpu}"));
    acceleration(gpu);
    ollama()?;
    // the installer only lays the infrastructure; local or API is the wizard's question
    if std::io::stdin().is_terminal() && std::io::stdout().is_terminal() {
        say("Launching the VeloGuard setup screen…");
        must(&["/opt/veloguard/bin/veloguard", "setup"])?;
    } else {
        say("Stack installed. The setup screen runs on first boot,");
        say("or launch it now:  veloguard setup");
    }
    say("Done.");
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_card_is_named_by_lspci() {
        assert_eq!(super::gpu("00:02.0 VGA: Intel\n01:00.0 3D: NVIDIA Corporation"), "nvidia");
        assert_eq!(super::gpu("VGA: Advanced Micro Devices, Inc. [AMD/ATI] Navi"), "amd");
        assert_eq!(super::gpu("VGA: Intel Iris Xe"), "cpu");
    }
}
