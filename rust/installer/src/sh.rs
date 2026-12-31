//! Running the tools the installation is made of — sfdisk, mkfs, cryptsetup,
//! unsquashfs, pacman, bootctl… — with their output logged, their failures
//! reported with what they said, and progress events for the front-end.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Instant;

pub type Res<T> = Result<T, String>;

pub struct Runner {
    /// JSON lines on stdout (the GUI reads them); otherwise readable lines on stderr
    pub events: bool,
    log: Option<Mutex<File>>,
    log_path: Option<PathBuf>,
    pub start: Instant,
}

impl Runner {
    pub fn new(events: bool, log: Option<&Path>) -> Runner {
        let log_path = log.map(|p| p.to_path_buf());
        let log = log.and_then(|p| OpenOptions::new().create(true).append(true).open(p).ok()).map(Mutex::new);
        Runner { events, log, log_path, start: Instant::now() }
    }

    /// Where the log is written, if anywhere.
    pub fn log_path(&self) -> Option<&Path> {
        self.log_path.as_deref()
    }

    pub fn log(&self, line: &str) {
        if let Some(l) = &self.log
            && let Ok(mut f) = l.lock()
        {
            let _ = writeln!(f, "[{:7.2}] {line}", self.start.elapsed().as_secs_f64());
        }
    }

    /// An event for the front-end: {"t":…, "kind":…, …}
    pub fn event(&self, kind: &str, fields: serde_json::Value) {
        let mut v = serde_json::json!({ "t": (self.start.elapsed().as_secs_f64() * 100.0).round() / 100.0, "kind": kind });
        if let (Some(o), serde_json::Value::Object(f)) = (v.as_object_mut(), fields) {
            o.extend(f);
        }
        self.log(&v.to_string());
        if self.events {
            // whoever was reading may be gone (a window closed, a session ended):
            // an installation under way finishes all the same
            let mut out = std::io::stdout();
            let _ = writeln!(out, "{v}").and_then(|()| out.flush());
        } else {
            match kind {
                "step" => {
                    if v["state"] == "start" {
                        eprintln!("[{:6.1}s] {}…", v["t"].as_f64().unwrap_or(0.0), v["title"].as_str().unwrap_or(""));
                    } else if v["state"] == "done" {
                        eprintln!("[{:6.1}s]   done ({:.1}s)", v["t"].as_f64().unwrap_or(0.0), v["secs"].as_f64().unwrap_or(0.0));
                    }
                }
                "progress" => {}
                "note" | "warn" => eprintln!("          {}", v["msg"].as_str().unwrap_or("")),
                _ => eprintln!("{v}"),
            }
        }
    }

    pub fn note(&self, msg: &str) {
        self.event("note", serde_json::json!({ "msg": msg }));
    }

    /// Something went wrong that doesn't stop the installation
    pub fn warn(&self, msg: &str) {
        self.event("warn", serde_json::json!({ "msg": msg }));
    }

    /// Run a program; its stdout back, a failure as "prog: <its stderr>".
    pub fn run(&self, prog: &str, args: &[&str]) -> Res<String> {
        self.run_env(prog, args, &[], None)
    }

    pub fn run_stdin(&self, prog: &str, args: &[&str], input: &[u8]) -> Res<String> {
        self.run_env(prog, args, &[], Some(input))
    }

    pub fn run_env(&self, prog: &str, args: &[&str], env: &[(&str, &str)], input: Option<&[u8]>) -> Res<String> {
        // never log what goes in on stdin (passphrases, passwords)
        self.log(&format!("$ {prog} {}", args.join(" ")));
        let mut c = Command::new(prog);
        c.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
        for (k, v) in env {
            c.env(k, v);
        }
        c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() });
        let mut child = c.spawn().map_err(|e| format!("{prog}: {e}"))?;
        if let Some(data) = input
            && let Some(mut si) = child.stdin.take()
        {
            si.write_all(data).map_err(|e| format!("{prog}: {e}"))?;
        }
        let out = child.wait_with_output().map_err(|e| format!("{prog}: {e}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let stderr = String::from_utf8_lossy(&out.stderr).to_string();
        if !stderr.trim().is_empty() {
            self.log(&format!("  stderr: {}", stderr.trim()));
        }
        if !out.status.success() {
            let why = if stderr.trim().is_empty() { stdout.trim().to_string() } else { stderr.trim().to_string() };
            return Err(format!("{prog} {}: {}", args.first().copied().unwrap_or(""), last_lines(&why, 3)));
        }
        Ok(stdout)
    }

    /// A program inside the new system (its pseudo-filesystems are mounted).
    pub fn chroot(&self, root: &Path, prog: &str, args: &[&str], env: &[(&str, &str)]) -> Res<String> {
        let r = root.to_string_lossy().to_string();
        let mut full: Vec<&str> = vec![r.as_str(), "/usr/bin/env", "-i",
            "PATH=/usr/local/sbin:/usr/local/bin:/usr/bin", "HOME=/root", "LANG=C.UTF-8", "TERM=dumb"];
        let kv: Vec<String> = env.iter().map(|(k, v)| format!("{k}={v}")).collect();
        full.extend(kv.iter().map(|s| s.as_str()));
        full.push(prog);
        full.extend_from_slice(args);
        self.run("chroot", &full)
    }

    /// Run a program, handing each stdout line to `line` as it comes
    /// (unsquashfs's percentage), its stderr kept for a failure.
    pub fn run_streaming(&self, prog: &str, args: &[&str], mut line: impl FnMut(&str)) -> Res<()> {
        self.log(&format!("$ {prog} {}", args.join(" ")));
        let mut child = Command::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("{prog}: {e}"))?;
        let stderr = child.stderr.take();
        let err_thread = std::thread::spawn(move || {
            let mut s = String::new();
            if let Some(e) = stderr {
                for l in BufReader::new(e).lines().map_while(Result::ok) {
                    s.push_str(&l);
                    s.push('\n');
                }
            }
            s
        });
        if let Some(out) = child.stdout.take() {
            // unsquashfs -percentage prints bare numbers, one per line
            for l in BufReader::new(out).lines().map_while(Result::ok) {
                line(&l);
            }
        }
        let status = child.wait().map_err(|e| format!("{prog}: {e}"))?;
        let err = err_thread.join().unwrap_or_default();
        if !err.trim().is_empty() {
            self.log(&format!("  stderr: {}", err.trim()));
        }
        if !status.success() {
            return Err(format!("{prog}: {}", last_lines(err.trim(), 3)));
        }
        Ok(())
    }
}

fn last_lines(s: &str, n: usize) -> String {
    let v: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    v[v.len().saturating_sub(n)..].join(" | ")
}

pub fn write(path: &Path, content: &str) -> Res<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    std::fs::write(path, content).map_err(|e| format!("{}: {e}", path.display()))
}

/// root.join() for an absolute path inside the target
pub fn at(root: &Path, abs: &str) -> PathBuf {
    root.join(abs.trim_start_matches('/'))
}
