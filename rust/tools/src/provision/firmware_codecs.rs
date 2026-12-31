//! veloguard-install-firmware-codecs — firmware, CPU microcode, GPU video
//! acceleration and media codecs: the kernel's drivers are useless without the
//! blobs most Wi-Fi/GPU/Bluetooth chips need.
//!   sudo install-firmware-codecs.sh
//! H.264/H.265/AAC are patent-encumbered: on Fedora they live in RPM Fusion, on
//! Debian in non-free. This enables them so playback works for everyone.
use super::{Step, check, hush, must, need_root, packaged, say, warn};
use crate::cmd;

// (libva-mesa-driver / mesa-vdpau no longer exist — mesa ships VA-API itself;
//  naming them made the whole transaction fail with "target not found")
const ARCH: &str = "linux-firmware sof-firmware intel-ucode amd-ucode mesa intel-media-driver libva-intel-driver libva-utils vdpauinfo \
                    gst-plugins-base gst-plugins-good gst-plugins-bad gst-plugins-ugly gst-libav ffmpeg";
const FEDORA: &str = "linux-firmware alsa-sof-firmware amd-gpu-firmware intel-gpu-firmware nvidia-gpu-firmware microcode_ctl \
                      mesa-va-drivers mesa-vdpau-drivers intel-media-driver libva-utils gstreamer1-plugins-base gstreamer1-plugins-good \
                      gstreamer1-plugins-bad-free gstreamer1-plugins-ugly gstreamer1-libav";
const DEBIAN: &str = "firmware-linux firmware-sof-signed intel-microcode amd64-microcode mesa-va-drivers mesa-vdpau-drivers va-driver-all \
                      vdpau-driver-all intel-media-va-driver-non-free vainfo gstreamer1.0-plugins-base gstreamer1.0-plugins-good \
                      gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly gstreamer1.0-libav ffmpeg";

fn with<'a>(command: &[&'a str], packages: &'a str) -> Vec<&'a str> {
    command.iter().copied().chain(packages.split_whitespace().filter(|p| packaged(p, std::env::consts::ARCH))).collect()
}

/// The initramfs again, so the microcode is loaded early.
fn regenerate(argv: &[&str], tool: &str) {
    say(&format!("regenerating initramfs{tool}…"));
    if cmd::run(argv) != 0 { warn(&format!("run {} yourself", argv.join(" "))); }
}

fn fedora() -> Step {
    if !cmd::ok(&["rpm", "-q", "rpmfusion-free-release"]) {
        say("enabling RPM Fusion (free + nonfree) for full codec support…");
        let (code, v) = cmd::feed(&["rpm", "-E", "%fedora"], b"");
        check(code)?;
        let url = |kind: &str| format!("https://mirrors.rpmfusion.org/{kind}/fedora/rpmfusion-{kind}-release-{v}.noarch.rpm");
        if cmd::run(&["dnf", "install", "-y", &url("free"), &url("nonfree")]) != 0 {
            warn("could not add RPM Fusion — restricted codecs may be unavailable");
        }
    }
    must(&with(&["dnf", "install", "-y"], FEDORA))?;
    // the codec-stripped Mesa/ffmpeg for the freeworld builds (H.264/H.265)
    hush(&["dnf", "swap", "-y", "mesa-va-drivers", "mesa-va-drivers-freeworld"]);
    hush(&["dnf", "swap", "-y", "mesa-vdpau-drivers", "mesa-vdpau-drivers-freeworld"]);
    if hush(&["dnf", "swap", "-y", "ffmpeg-free", "ffmpeg", "--allowerasing"]) != 0 {
        hush(&["dnf", "install", "-y", "ffmpeg", "--allowerasing"]);
    }
    regenerate(&["dracut", "-f"], " (dracut)");
    Ok(())
}

pub fn main(_: &[String]) -> Step {
    need_root("run as root (sudo ./install-firmware-codecs.sh)")?;
    if cmd::have("pacman") {
        say("Arch base");
        must(&with(&["pacman", "-Syu", "--noconfirm", "--needed"], ARCH))?;
        say("regenerating initramfs (mkinitcpio)…");
        if cmd::run(&["mkinitcpio", "-P"]) != 0 { warn("run mkinitcpio -P yourself"); }
    } else if cmd::have("dnf") {
        say("Fedora base");
        fedora()?;
    } else if cmd::have("apt-get") {
        say("Debian/Ubuntu base");
        warn("ensure your apt sources include: contrib non-free non-free-firmware");
        must(&["apt-get", "update"])?; // contrib and non-free components needed
        if cmd::run(&with(&["apt-get", "install", "-y"], DEBIAN)) != 0 { warn("some packages need contrib/non-free enabled"); }
        regenerate(&["update-initramfs", "-u"], "");
    } else {
        warn("unknown distro — install: linux-firmware, CPU microcode, VA-API drivers, gstreamer + ffmpeg");
        return Err(1);
    }
    say("Done. Firmware + microcode + codecs installed. Reboot to load microcode early.");
    say("Verify GPU video decode after reboot:  vainfo");
    Ok(())
}
