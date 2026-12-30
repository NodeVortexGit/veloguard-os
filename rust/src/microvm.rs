//! The 'vm' tier — detonate a suspicious file in a Firecracker micro-VM and watch.
//!
//! A separate kernel (KVM), no network device at all, a read-only root
//! filesystem, and RAM-only scratch space: the sample runs for a few seconds
//! and the guest reports what it printed, which files it created and what was
//! still running. That record goes to the agent writing the incident report —
//! "what did it try to do?" — without the sample ever touching this machine's
//! kernel, files or network.
//!
//! Images (install-sandbox.sh --firecracker): a guest kernel (vmlinux) and a
//! root filesystem (rootfs.ext4) with VeloGuard's /vg-init baked in, under
//! /var/lib/veloguard/microvm (or ~/.local/share/veloguard/microvm). Runs as
//! the person (needs /dev/kvm), never as root.

use crate::sys;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const MAX_SAMPLE: u64 = 256 << 20; // bigger files aren't detonated
const MAX_OUTPUT: usize = 64 << 10; // what the guest may print back (it also caps itself)
const MEM_MIB: u32 = 512;

fn image_dirs() -> [PathBuf; 2] {
    let data = std::env::var("XDG_DATA_HOME").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| format!("{}/.local/share", sys::home()));
    [PathBuf::from("/var/lib/veloguard/microvm"), Path::new(&data).join("veloguard/microvm")]
}

pub fn images() -> Option<(PathBuf, PathBuf)> {
    image_dirs().into_iter().map(|d| (d.join("vmlinux"), d.join("rootfs.ext4"))).find(|(k, r)| k.is_file() && r.is_file())
}

/// Can this machine detonate? Err says what's missing.
pub fn ready() -> Result<(), &'static str> {
    if sys::which("firecracker").is_none() {
        return Err("Firecracker isn't installed (install-sandbox.sh --firecracker)");
    }
    if !sys::read_write("/dev/kvm") {
        return Err("no access to /dev/kvm");
    }
    if images().is_none() {
        return Err("the micro-VM images aren't there (install-sandbox.sh --firecracker)");
    }
    if sys::which("mkfs.ext4").is_none() {
        return Err("mkfs.ext4 (e2fsprogs) is missing");
    }
    Ok(())
}

/// How the guest should start the sample, by what it is.
fn runner(name: &str, head: &[u8]) -> &'static str {
    let low = name.to_lowercase();
    let ends = |x: &[&str]| x.iter().any(|e| low.ends_with(e));
    if head.starts_with(b"\x7fELF") || head.starts_with(b"#!") {
        "./sample"
    } else if ends(&[".py"]) {
        "python3 ./sample"
    } else if ends(&[".sh", ".bash", ".run"]) {
        "sh ./sample"
    } else if ends(&[".pl"]) {
        "perl ./sample"
    } else {
        "./sample"
    }
}

fn vm_config(kernel: &Path, rootfs: &Path, sample: &Path, seconds: u64) -> Value {
    json!({
        "boot-source": {"kernel_image_path": kernel, "boot_args": format!(
            "console=ttyS0 reboot=k panic=1 pci=off ro quiet init=/vg-init vg.seconds={seconds}")},
        "drives": [
            {"drive_id": "rootfs", "path_on_host": rootfs, "is_root_device": true, "is_read_only": true},
            {"drive_id": "sample", "path_on_host": sample, "is_root_device": false, "is_read_only": true}],
        "machine-config": {"vcpu_count": 1, "mem_size_mib": MEM_MIB},
        "network-interfaces": [], // no NIC: the sample can't reach anything
    })
}

/// The guest prints VG-BEGIN … VG-END exit=N, VG-NEWFILES …, VG-PROCS …, VG-DONE.
pub fn parse_console(text: &str) -> Value {
    #[derive(Clone, Copy, PartialEq)]
    enum Sec { None, Out, Files, Procs }
    let (mut sec, mut exit, mut done) = (Sec::None, Value::Null, false);
    let (mut out, mut files, mut procs) = (Vec::new(), Vec::new(), Vec::new());
    for line in text.lines() {
        let s = line.trim_end_matches('\r');
        match s {
            "VG-BEGIN" => sec = Sec::Out,
            "VG-NEWFILES" => sec = Sec::Files,
            "VG-PROCS" => sec = Sec::Procs,
            "VG-DONE" => { done = true; sec = Sec::None; }
            _ if s.starts_with("VG-END") => {
                sec = Sec::None;
                if let Some(n) = s.split_once("exit=").and_then(|(_, n)| n.trim().parse::<i64>().ok()) { exit = n.into(); }
            }
            _ => match sec { Sec::Out => out.push(s), Sec::Files => files.push(s), Sec::Procs => procs.push(s), Sec::None => {} },
        }
    }
    let list = |v: Vec<&str>, n: usize| v.into_iter().filter(|x| !x.trim().is_empty()).take(n).map(Value::from).collect::<Vec<_>>();
    json!({"output": sys::tail(&out.join("\n"), 16000), "exit": exit, "new_files": list(files, 100), "processes": list(procs, 60),
           "completed": done})
}

/// Run `path` inside a throwaway micro-VM. Always an answer: {"ok", …}.
pub fn detonate(path: &str, seconds: u64) -> Value {
    detonate_(Path::new(path), seconds.clamp(5, 120)).unwrap_or_else(|e| json!({"ok": false, "error": e}))
}

fn detonate_(src: &Path, seconds: u64) -> Result<Value, String> {
    ready()?;
    let md = std::fs::metadata(src).map_err(|e| format!("can't read the sample ({e})"))?;
    if md.len() > MAX_SAMPLE {
        return Err("the sample is too big to detonate (>256 MiB)".into());
    }
    let (kernel, rootfs) = images().ok_or("the micro-VM images aren't there")?;
    let io = |e: std::io::Error| format!("micro-VM failed: {e}");
    let work = sys::TempDir::new("vg-microvm-").map_err(io)?;
    let s = work.join("s");
    std::fs::create_dir(&s).map_err(io)?;
    let mut head = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(std::fs::File::open(src).map_err(io)?, 64), &mut head).map_err(io)?;
    let name = src.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    std::io::copy(&mut std::fs::File::open(src).map_err(io)?, &mut std::fs::File::create(s.join("sample")).map_err(io)?).map_err(io)?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(s.join("sample"), std::fs::Permissions::from_mode(0o755)).map_err(io)?;
    std::fs::write(s.join("run.sh"), format!("#!/bin/sh\ncd /tmp/vg\nexec {}\n", runner(&name, &head))).map_err(io)?;
    std::fs::write(s.join("name"), format!("{}\n", sys::head(&name, 200))).map_err(io)?;
    let img = work.join("sample.ext4");
    std::fs::File::create(&img).and_then(|f| f.set_len((16 << 20).max(md.len() * 2 + (8 << 20)))).map_err(io)?;
    let (sp, ip) = (s.to_string_lossy().into_owned(), img.to_string_lossy().into_owned());
    let r = sys::capture(&mut sys::command(&["mkfs.ext4", "-q", "-F", "-d", &sp, &ip]), None, Some(Duration::from_secs(60))).map_err(io)?;
    if !r.ok() {
        return Err(format!("couldn't build the sample disk: {}", sys::head(r.err_text().trim(), 200)));
    }
    let cfg = work.join("vm.json");
    std::fs::write(&cfg, vm_config(&kernel, &rootfs, &img, seconds).to_string()).map_err(io)?;
    let t0 = Instant::now();
    // its console to a file: what's there counts even when the VM has to be stopped
    let console = work.join("console");
    let log = std::fs::File::create(&console).map_err(io)?;
    use std::os::unix::process::CommandExt;
    let mut child = std::process::Command::new("firecracker")
        .args(["--no-api", "--config-file"]).arg(&cfg).args(["--level", "Error", "--log-path"]).arg(work.join("fc.log"))
        .current_dir(&work.0).stdin(std::process::Stdio::null()).stdout(log.try_clone().map_err(io)?).stderr(log)
        .process_group(0).spawn().map_err(io)?;
    while child.try_wait().map_err(io)?.is_none() {
        if t0.elapsed() > Duration::from_secs(seconds + 40) {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let took = (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0;
    let raw = std::fs::read(&console).unwrap_or_default();
    let mut res = parse_console(&sys::backslashed(&raw[..raw.len().min(MAX_OUTPUT * 4)]));
    res["ok"] = true.into();
    res["seconds"] = seconds.into();
    res["duration"] = took.into();
    res["network"] = "none (no network device in the VM)".into();
    if res["completed"] != true {
        res["note"] = "the VM didn't finish cleanly (crashed, hung, or the sample stopped it)".into();
    }
    Ok(res)
}

pub fn as_text(res: &Value) -> String {
    if res["ok"] != true {
        return format!("(not detonated: {})", res["error"].as_str().unwrap_or("?"));
    }
    let list = |k: &str| {
        let v: Vec<&str> = res[k].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        if v.is_empty() { "(none)".to_string() } else { v.join("\n") }
    };
    let exit = res["exit"].as_i64().map(|n| n.to_string()).unwrap_or_else(|| "none".into());
    let mut parts = vec![format!("Ran {} s in a Firecracker micro-VM, no network ({} s wall); exit code: {exit}", res["seconds"], res["duration"])];
    if let Some(n) = res["note"].as_str() { parts.push(n.into()); }
    let out = res["output"].as_str().unwrap_or("").trim();
    parts.push(format!("Output:\n{}", if out.is_empty() { "(nothing)" } else { out }));
    parts.push(format!("Files it created:\n{}", list("new_files")));
    parts.push(format!("Processes still running at the end:\n{}", list("processes")));
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_console_is_parsed() {
        let r = parse_console("boot noise\nVG-BEGIN\r\nhello\nworld\nVG-END exit=3\nVG-NEWFILES\n/tmp/evil\n\nVG-PROCS\n  42 1 sh sh -c x\nVG-DONE\n");
        assert_eq!((r["output"].as_str(), r["exit"].as_i64(), r["completed"].as_bool()), (Some("hello\nworld"), Some(3), Some(true)));
        assert_eq!(r["new_files"], json!(["/tmp/evil"]));
        assert_eq!(r["processes"].as_array().unwrap().len(), 1);
        let r = parse_console("VG-BEGIN\nhalf");
        assert!(r["completed"] == false && r["exit"].is_null() && r["output"] == "half");
    }

    #[test]
    fn the_vm_has_no_network_and_read_only_disks() {
        let c = vm_config(Path::new("/k"), Path::new("/r"), Path::new("/s"), 30);
        assert_eq!(c["network-interfaces"], json!([]));
        assert!(c["drives"].as_array().unwrap().iter().all(|d| d["is_read_only"] == true));
        assert!(c["boot-source"]["boot_args"].as_str().unwrap().contains("vg.seconds=30"));
    }

    #[test]
    fn how_a_sample_is_started() {
        for (name, head, want) in [("x", b"\x7fELF..".as_slice(), "./sample"), ("x.py", b"import os", "python3 ./sample"),
                                   ("x.py", b"#!/usr/bin/env python3", "./sample"), ("X.SH", b"echo", "sh ./sample"),
                                   ("a.pl", b"print", "perl ./sample"), ("a", b"??", "./sample")] {
            assert_eq!(runner(name, head), want, "{name}");
        }
    }

    #[test]
    fn not_ready_is_an_answer_not_a_crash() {
        if ready().is_ok() { return; }
        let r = detonate("/bin/true", 5);
        assert_eq!(r["ok"], false);
        assert!(as_text(&r).starts_with("(not detonated: "));
    }
}
