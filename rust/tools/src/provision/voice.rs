//! veloguard-install-voice — "Hey Guard": the voice engines (optional). The
//! program is veloguard-voiced (rust/voice); this fetches what it runs on —
//! sherpa-onnx's library and, for it, a wake-word spotter, a speaker embedding
//! (voice ID), silero VAD, Whisper (speech to text) and Piper (text to speech).
//! About 260 MB into /opt/veloguard/voice-models (root-owned, read-only, SHA-256
//! checked; updates leave it alone). Nothing listens until a person turns it on:
//! veloguard-voice on. Run again, it fetches only what's missing.
//!   sudo install-voice.sh
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::{Step, file, mkdirs, need_root, say, warn};
use crate::{cmd, files};

const SHERPA: &str = "https://github.com/k2-fsa/sherpa-onnx/releases/download";
const WHISPER: &str = "https://huggingface.co/csukuangfj/sherpa-onnx-whisper-base.en/resolve/main";
const WHEELS: &str = "https://files.pythonhosted.org/packages";
const KWS: &str = "sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01";

/// The library, exactly the version veloguard-voiced is written for
/// (rust/voice/src/sherpa.rs: VERSION), out of its Python wheel: a plain zip.
fn library(arch: &str) -> Option<(&'static str, &'static str)> {
    match arch {
        "x86_64" => Some(("b6/ca/e27c1fb5c54b181d4a5450f3d5c789d9da02eb42dc9b20cfdab5dda4c864/sherpa_onnx_core-1.13.8-py3-none-manylinux2014_x86_64.whl",
                          "4da90acf435373d7b2ba9cc0be806e7e274d28f63f5780880b5dea6721626e36")),
        "aarch64" => Some(("9c/72/02227b14cd3fb3d504a8814ad144ed321a53331948c893821e02f4abb1d7/sherpa_onnx_core-1.13.8-py3-none-manylinux2014_aarch64.whl",
                           "a51a03d55c376c32e15dd63ea852236042ba91a5cd73e253bbf7cf21f6582ba9")),
        _ => None,
    }
}

/// Is the file there, with this SHA-256?
fn matches(path: &str, sum: &str) -> bool {
    let hash = || -> std::io::Result<String> {
        let (mut f, mut h, mut buf) = (std::fs::File::open(path)?, Sha256::new(), vec![0; 1 << 16]);
        loop {
            match f.read(&mut buf)? {
                0 => return Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect()),
                n => h.update(&buf[..n]),
            }
        }
    };
    Path::new(path).is_file() && hash().is_ok_and(|h| h == sum)
}

struct Models(String);

impl Models {
    /// Download, check, then move into place: never a half-written or
    /// unverified model where the listener would load it.
    fn fetch(&self, name: &str, sum: &str, url: &str) -> Step {
        let dest = format!("{}/{name}", self.0);
        if matches(&dest, sum) { return Ok(()); }
        let (dir, base) = dest.rsplit_once('/').unwrap_or((".", &dest));
        mkdirs(dir)?;
        let tmp = file(&dest, files::Temp::file(dir, &format!("{base}.")))?;
        let at = tmp.path().to_string_lossy().into_owned();
        if cmd::run(&["curl", "-fsSL", "--retry", "3", "--max-time", "900", "-o", &at, url]) != 0 {
            warn(&format!("download failed: {url}"));
            return Err(1);
        }
        if !matches(&at, sum) {
            warn(&format!("checksum mismatch: {url} — not installed"));
            return Err(1);
        }
        file(&at, std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o644)))?;
        file(&dest, tmp.keep(&dest))
    }

    /// An archive's files (`which`: for bsdtar), all or none of them, unless
    /// that very archive is what's there.
    fn unpack(&self, name: &str, sum: &str, url: &str, which: &[&str]) -> Step {
        let dir = format!("{}/{name}", self.0);
        if files::read(format!("{dir}/.from")).trim_end_matches('\n') == sum { return Ok(()); }
        self.fetch(&format!("{name}.archive"), sum, url)?;
        let (archive, new) = (format!("{dir}.archive"), format!("{dir}.new"));
        remove(&new)?;
        mkdirs(&new)?;
        if cmd::run(&[&["bsdtar", "-xf", &archive, "-C", &new, "--no-same-owner"], which].concat()) != 0 {
            warn(&format!("couldn't unpack {url}"));
            return Err(1);
        }
        file(&new, std::fs::write(format!("{new}/.from"), format!("{sum}\n")))?;
        remove(&dir)?;
        file(&dir, std::fs::rename(&new, &dir))?;
        let _ = std::fs::remove_file(archive);
        Ok(())
    }
}

/// `rm -rf`
fn remove(path: &str) -> Step {
    let gone = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(_) => Ok(()),
    };
    file(path, gone)
}

/// `chmod -R a+rX`: links met on the way are left alone.
fn readable(path: &Path, top: bool) -> Step {
    let link = !top && path.is_symlink();
    if link { return Ok(()); }
    let meta = file(path, std::fs::metadata(path))?;
    let mut mode = meta.permissions().mode() & 0o7777 | 0o444;
    if meta.is_dir() || mode & 0o111 != 0 { mode |= 0o111; }
    file(path, std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)))?;
    if meta.is_dir() {
        for e in file(path, std::fs::read_dir(path))?.flatten() {
            readable(&e.path(), false)?;
        }
    }
    Ok(())
}

pub fn main(_: &[String]) -> Step {
    need_root("run as root (sudo)")?;
    // SAFETY: only sets this process's file mode mask
    unsafe { libc::umask(0o022) };
    let models = Models(cmd::env_or("VELOGUARD_VOICE_MODELS", "/opt/veloguard/voice-models"));
    let arch = cmd::out(&["uname", "-m"]);
    let Some((wheel, wheel_sum)) = library(&arch) else {
        warn(&format!("no voice engines for {arch}"));
        return Err(1);
    };
    // the microphone comes through PipeWire's PulseAudio side (parecord), else ALSA
    let sound = ["pacman", "-S", "--noconfirm", "--needed", "libpulse", "alsa-utils", "libarchive"];
    if cmd::have("pacman") && cmd::pacman(|| i32::from(!cmd::ok(&sound))) != 0 {
        warn("couldn't add libpulse/alsa-utils — the listener needs parecord or arecord");
    }

    say(&format!("fetching the voice engines into {} …", models.0));
    let m = &models;
    let whisper = |name: &str, sum: &str| m.fetch(&format!("whisper/base.en/{name}"), sum, &format!("{WHISPER}/{name}"));
    let failed = std::thread::scope(|s| {
        let jobs = [
            s.spawn(|| m.unpack("lib", wheel_sum, &format!("{WHEELS}/{wheel}"),
                                &["--strip-components", "2", "sherpa_onnx/lib/libsherpa-onnx-c-api.so", "sherpa_onnx/lib/libonnxruntime.so*"])),
            s.spawn(|| m.unpack(&format!("kws/{KWS}"), "f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a",
                                &format!("{SHERPA}/kws-models/{KWS}.tar.bz2"), &["--strip-components", "1", "--exclude", "*/test_wavs"])),
            s.spawn(|| m.unpack("piper", "9e3febfacf0abf4270172d2958bcec246032b7e88efc2720840cc80c93de334e",
                                &format!("{SHERPA}/tts-models/vits-piper-en_US-lessac-medium.tar.bz2"),
                                &["--strip-components", "1", "-s", r"/en_US-lessac-medium\.onnx/voice.onnx/"])),
            s.spawn(|| m.fetch("spk/campplus.onnx", "98daf9bcf1c8abf3db374fec4c27a5eda7c58705bb3f180d057b085a72a88bb5",
                               &format!("{SHERPA}/speaker-recongition-models/3dspeaker_speech_campplus_sv_en_voxceleb_16k.onnx"))),
            s.spawn(|| m.fetch("vad/silero_vad.onnx", "9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6",
                               &format!("{SHERPA}/asr-models/silero_vad.onnx"))),
            s.spawn(|| whisper("base.en-encoder.int8.onnx", "ef6b936f4c9b1d90a3b68634b60c4ed8576b26172b33c2535ec0e933c9edb823")),
            s.spawn(|| whisper("base.en-decoder.int8.onnx", "f7162ad6db2dbef16cfaeaa7f945b9d7dd9c1b8d472f6aca82f2273d185e4d41")),
            s.spawn(|| whisper("base.en-tokens.txt", "306cd27f03c1a714eca7108e03d66b7dc042abe8c258b44c199a7ed9838dd930")),
        ];
        // every one is waited for
        jobs.map(|j| !matches!(j.join(), Ok(Ok(())))).contains(&true)
    });
    if failed {
        warn("the voice engines aren't complete — run this again (it keeps what it has)");
        return Err(1);
    }
    // what the Python assistant of before had here
    for old in ["model.bin", "config.json", "tokenizer.json", "vocabulary.txt"] {
        let _ = std::fs::remove_file(format!("{}/whisper/base.en/{old}", models.0));
    }
    readable(Path::new(&models.0), true)?;

    say("Voice is installed. Each person turns it on for themselves:");
    say("  veloguard-voice on        # listen for “Hey Guard” (also: the quick panel's Hey Guard tile)");
    say("  veloguard-voice enroll    # Voice ID: only your voice wakes it");
    say("Another voice to answer with: VELOGUARD_TTS=cmd and VELOGUARD_TTS_CMD (see veloguard/README.md).");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // (the pinned files can't be had in a test: a file:// one stands for them)
    #[test]
    fn only_a_checked_download_takes_its_place() {
        let d = files::Temp::folder("vg-voice-").unwrap();
        let at = |n: &str| d.path().join(n).to_string_lossy().into_owned();
        std::fs::write(at("src"), "abc").unwrap();
        let (url, m) = (format!("file://{}", at("src")), Models(at("models")));
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(m.fetch("a/one", &"0".repeat(64), &url), Err(1));
        assert_eq!(std::fs::read_dir(at("models/a")).unwrap().count(), 0);
        assert_eq!(m.fetch("a/one", abc, &url), Ok(()));
        assert_eq!(std::fs::metadata(at("models/a/one")).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!(m.fetch("a/one", abc, "file:///nowhere"), Ok(()));
        std::fs::set_permissions(at("models/a/one"), std::fs::Permissions::from_mode(0o600)).unwrap();
        readable(Path::new(&at("models")), true).unwrap();
        assert_eq!(std::fs::metadata(at("models/a/one")).unwrap().permissions().mode() & 0o777, 0o644);
    }
}
