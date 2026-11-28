//! Running child processes without console windows, with live line output.

use std::collections::VecDeque;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// A command that never flashes a console window and sees a PATH refreshed from
/// the registry, so tools installed while the launcher is open are found.
pub fn command(program: &str, path_env: &str) -> Command {
    let mut c = Command::new(program);
    c.creation_flags(CREATE_NO_WINDOW);
    c.env("PATH", path_env);
    c.env("GIT_TERMINAL_PROMPT", "0");
    c.stdin(Stdio::null());
    c
}

/// `powershell.exe -File script args…`, with the module path `build.cmd` sets so an
/// inherited PowerShell 7 environment cannot break Windows PowerShell 5.1.
pub fn powershell_file(script: &Path, args: &[String], path_env: &str) -> Command {
    let mut c = command("powershell.exe", path_env);
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let sr = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    c.env(
        "PSModulePath",
        format!(r"{pf}\WindowsPowerShell\Modules;{sr}\System32\WindowsPowerShell\v1.0\Modules"),
    );
    c.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"]);
    c.arg(script);
    c.args(args);
    c
}

pub struct Captured {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

pub fn capture(cmd: &mut Command) -> Result<Captured, String> {
    let out = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("Could not start {:?}: {e}", cmd.get_program()))?;
    Ok(Captured {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).trim().to_string(),
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

pub struct Streamed {
    pub code: i32,
    /// The last lines of combined output, for error messages and prompt detection.
    pub tail: Vec<String>,
}

/// Run to completion, handing every output line (split on `\n` and `\r`, so git's
/// progress counters arrive as they update) to `on_line`.
pub fn stream(mut cmd: Command, mut on_line: impl FnMut(&str)) -> Result<Streamed, String> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start {:?}: {e}", cmd.get_program()))?;
    let (tx, rx) = mpsc::channel::<String>();
    let mut readers = Vec::new();
    for pipe in [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        readers.push(thread::spawn(move || read_lines(pipe, tx)));
    }
    drop(tx);
    let mut tail: VecDeque<String> = VecDeque::new();
    for line in rx {
        on_line(&line);
        if tail.len() == 80 {
            tail.pop_front();
        }
        tail.push_back(line);
    }
    for r in readers {
        let _ = r.join();
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    Ok(Streamed { code: status.code().unwrap_or(-1), tail: tail.into() })
}

fn read_lines(mut pipe: Box<dyn Read + Send>, tx: mpsc::Sender<String>) {
    let mut buf = [0u8; 4096];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let n = match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &b in &buf[..n] {
            if b == b'\n' || b == b'\r' {
                flush(&mut pending, &tx);
            } else {
                pending.push(b);
            }
        }
    }
    flush(&mut pending, &tx);
}

fn flush(pending: &mut Vec<u8>, tx: &mpsc::Sender<String>) {
    if pending.is_empty() {
        return;
    }
    let line = String::from_utf8_lossy(pending).trim_end().to_string();
    pending.clear();
    if !line.trim().is_empty() {
        let _ = tx.send(line);
    }
}

/// Machine + user PATH as currently stored in the registry, with extra folders first.
pub fn fresh_path(extra_first: &[&Path]) -> String {
    let current = std::env::var("PATH").unwrap_or_default();
    let mut c = Command::new("powershell.exe");
    c.creation_flags(CREATE_NO_WINDOW).stdin(Stdio::null()).args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        "[Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [Environment]::GetEnvironmentVariable('Path','User')",
    ]);
    let stored = capture(&mut c).map(|o| o.stdout).unwrap_or_default();
    let mut parts: Vec<String> = extra_first.iter().map(|p| p.display().to_string()).collect();
    for p in stored.split(';').chain(current.split(';')) {
        let p = p.trim();
        if !p.is_empty() && !parts.iter().any(|q| q.eq_ignore_ascii_case(p)) {
            parts.push(p.to_string());
        }
    }
    parts.join(";")
}

/// Whether a process with this image name is running.
pub fn is_running(image: &str, path_env: &str) -> bool {
    let mut c = command("tasklist.exe", path_env);
    c.args(["/FI", &format!("IMAGENAME eq {image}"), "/NH", "/FO", "CSV"]);
    match capture(&mut c) {
        Ok(o) => o.stdout.to_ascii_lowercase().contains(&format!("\"{}\"", image.to_ascii_lowercase())),
        Err(_) => false,
    }
}
