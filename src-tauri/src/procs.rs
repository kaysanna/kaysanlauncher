//! Running child processes without console windows, with live line output.

use std::collections::VecDeque;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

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
pub fn stream(cmd: Command, on_line: impl FnMut(&str)) -> Result<Streamed, String> {
    stream_until(cmd, &|| false, on_line)
}

/// The same, but ends the program as soon as `cancelled` says so.
pub fn stream_until(mut cmd: Command, cancelled: &dyn Fn() -> bool, mut on_line: impl FnMut(&str)) -> Result<Streamed, String> {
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
    let mut push = |line: String, tail: &mut VecDeque<String>| {
        on_line(&line);
        if tail.len() == 80 {
            tail.pop_front();
        }
        tail.push_back(line);
    };
    // Finish when the script itself exits, not when its pipes close: play scripts
    // start servers that inherit the output handles and keep them open for as long
    // as they run, so waiting for end-of-file would hang until the servers stop.
    let status = loop {
        if cancelled() {
            let _ = child.kill();
            break child.wait().map_err(|e| e.to_string())?;
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => push(line, &mut tail),
            Err(mpsc::RecvTimeoutError::Disconnected) => break child.wait().map_err(|e| e.to_string())?,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            // Collect whatever the script wrote just before exiting, then stop
            // listening; reader threads still attached to server handles are left
            // to end on their own.
            let deadline = Instant::now() + Duration::from_millis(800);
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match rx.recv_timeout(left) {
                    Ok(line) => push(line, &mut tail),
                    Err(_) => break,
                }
            }
            break status;
        }
    };
    drop(readers);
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

/// `path_env` with `dir` in front.
pub fn first_on_path(dir: &Path, path_env: &str) -> String {
    let dir = dir.display().to_string();
    let rest = path_env.split(';').filter(|p| !p.eq_ignore_ascii_case(&dir));
    std::iter::once(dir.as_str()).chain(rest).collect::<Vec<_>>().join(";")
}

/// Names of running processes whose executable lives under `dir` (e.g. a server
/// started from a checkout).
pub fn running_under(dir: &Path, path_env: &str) -> Vec<String> {
    let mut c = command("powershell.exe", path_env);
    let d = dir.display().to_string().replace('\x27', "''");
    c.args([
        "-NoProfile",
        "-NonInteractive",
        "-Command",
        &format!("Get-Process | Where-Object {{ $_.Path -and $_.Path.StartsWith('{d}', [StringComparison]::OrdinalIgnoreCase) }} | ForEach-Object {{ $_.ProcessName }}"),
    ]);
    capture(&mut c).map(|o| o.stdout.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()).unwrap_or_default()
}

pub enum PortOwner {
    /// A private-server process (from any checkout) was holding the port and was stopped.
    Freed { port: String, name: String, pid: u32 },
    /// Some other program holds the port; it's left alone.
    Busy { port: String, name: String, path: String },
}

/// Free the given ports before the servers start. Owners that are private-server
/// processes (remielle-/zetsa- servers, the kaysanrooms asset mirror's Python, or
/// anything run from a kaysanrooms/azurepro folder) are stopped, whichever checkout
/// they came from; any other program is only reported.
pub fn clear_ports(ports: &[(u16, bool)], path_env: &str) -> Vec<PortOwner> {
    if ports.is_empty() {
        return Vec::new();
    }
    let specs: Vec<String> = ports.iter().map(|(p, udp)| format!("'{p}/{}'", if *udp { "udp" } else { "tcp" })).collect();
    let script = format!(
        r#"$ErrorActionPreference = 'SilentlyContinue'
$freed = $false
foreach ($spec in @({specs})) {{
    $port, $proto = $spec.Split('/')
    $owners = if ($proto -eq 'udp') {{ Get-NetUDPEndpoint -LocalPort $port }} else {{ Get-NetTCPConnection -State Listen -LocalPort $port }}
    foreach ($procId in @($owners | Select-Object -ExpandProperty OwningProcess -Unique)) {{
        if ($procId -le 4) {{ continue }}
        $p = Get-CimInstance Win32_Process -Filter "ProcessId=$procId"
        if (!$p) {{ continue }}
        $path = [string]$p.ExecutablePath
        $cmd = [string]$p.CommandLine
        $ours = $p.Name -match '^(remielle|zetsa)-' -or $cmd -match '_assets\.py' -or $path -match '\\(kaysanrooms|azurepro)\\'
        if ($ours) {{
            Stop-Process -Id $procId -Force
            $freed = $true
            Write-Output "freed|$spec|$($p.Name)|$procId"
        }} else {{
            Write-Output "busy|$spec|$($p.Name)|$path"
        }}
    }}
}}
if ($freed) {{ Start-Sleep -Milliseconds 700 }}"#,
        specs = specs.join(", ")
    );
    let mut c = command("powershell.exe", path_env);
    c.args(["-NoProfile", "-NonInteractive", "-Command", &script]);
    let out = capture(&mut c).map(|o| o.stdout).unwrap_or_default();
    out.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.trim().splitn(4, '|').collect();
            match f.as_slice() {
                ["freed", port, name, pid] => Some(PortOwner::Freed { port: port.to_string(), name: name.to_string(), pid: pid.parse().unwrap_or(0) }),
                ["busy", port, name, path] => Some(PortOwner::Busy { port: port.to_string(), name: name.to_string(), path: path.to_string() }),
                _ => None,
            }
        })
        .collect()
}

/// Whether the game is running from the chosen game folder.
///
/// Only a process named `image` whose executable sits inside `folder` counts. The
/// official game, or another copy elsewhere, often uses the same image name and must
/// not block launching the private-server copy. With no folder chosen nothing counts.
pub fn game_running(image: &str, folder: Option<&str>) -> bool {
    let Some(folder) = folder.filter(|f| !f.trim().is_empty()) else { return false };
    let root = normalized(Path::new(folder));
    image_paths(image).iter().any(|(_, exe)| inside(&normalized(exe), &root))
}

/// Process id of `image` running from inside `folder`, if there is one.
pub fn game_pid(image: &str, folder: &str) -> Option<u32> {
    let root = normalized(Path::new(folder));
    image_paths(image).into_iter().find(|(_, exe)| inside(&normalized(exe), &root)).map(|(pid, _)| pid)
}

/// Lower-cased absolute path with `\` separators, no `\\?\` prefix and no trailing `\`.
/// Resolves junctions and `subst` drives where it can, so both sides compare alike.
fn normalized(p: &Path) -> String {
    let resolved = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let s = resolved.display().to_string().replace('/', "\\");
    let s = s.strip_prefix(r"\\?\UNC\").map(|r| format!(r"\\{r}")).unwrap_or(s);
    let s = s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s);
    s.trim_end_matches('\\').to_lowercase()
}

fn inside(path: &str, root: &str) -> bool {
    path.len() > root.len() && path.starts_with(root) && path.as_bytes()[root.len()] == b'\\'
}

/// Process ids and full executable paths of running processes named `image`
/// (case-insensitive). A process whose path can't be read is skipped.
fn image_paths(image: &str) -> Vec<(u32, std::path::PathBuf)> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION};

    let want = image.to_lowercase();
    let mut found = Vec::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return found;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry) != 0;
        while ok {
            let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
            if name.to_lowercase() == want {
                // PROCESS_QUERY_LIMITED_INFORMATION is allowed even for elevated and
                // protected (anti-cheat) processes.
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, entry.th32ProcessID);
                if !h.is_null() {
                    let mut buf = vec![0u16; 32768];
                    let mut size = buf.len() as u32;
                    if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut size) != 0 {
                        found.push((entry.th32ProcessID, std::path::PathBuf::from(String::from_utf16_lossy(&buf[..size as usize]))));
                    }
                    CloseHandle(h);
                }
            }
            ok = Process32NextW(snap, &mut entry) != 0;
        }
        CloseHandle(snap);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The private-server copy and the official game share an exe name; only the copy
    /// inside the chosen folder may count as running.
    #[test]
    fn game_running_only_counts_the_chosen_folder() {
        let base = std::env::temp_dir().join(format!("kl-game-running-{}", std::process::id()));
        let ours = base.join("PS Client");
        let official = base.join("Official");
        let lookalike = base.join("PS Client Old"); // starts with the same text as `ours`
        for d in [&ours, &official, &lookalike] {
            std::fs::create_dir_all(d).unwrap();
        }
        let image = format!("klfakegame{}.exe", std::process::id());
        let ping = Path::new(&std::env::var("SystemRoot").unwrap()).join(r"System32\PING.EXE");
        let start = |dir: &Path| {
            let exe = dir.join(&image);
            std::fs::copy(&ping, &exe).unwrap();
            Command::new(&exe).args(["-n", "30", "127.0.0.1"]).creation_flags(CREATE_NO_WINDOW).stdout(Stdio::null()).spawn().unwrap()
        };
        let folder = ours.display().to_string();

        let mut other = start(&official);
        let mut near = start(&lookalike);
        thread::sleep(Duration::from_millis(500));
        assert!(!game_running(&image, Some(&folder)), "the official copy must not block the chosen folder");
        assert!(!game_running(&image, None), "nothing counts without a chosen folder");

        let mut mine = start(&ours);
        thread::sleep(Duration::from_millis(500));
        assert!(game_running(&image, Some(&folder)));
        assert!(game_running(&image.to_uppercase(), Some(&(folder.to_uppercase() + "\\"))), "case and trailing slash don't matter");
        assert!(game_running(&image, Some(&official.display().to_string())));

        mine.kill().unwrap();
        let _ = mine.wait();
        thread::sleep(Duration::from_millis(300));
        assert!(!game_running(&image, Some(&folder)), "closing our copy is noticed while the official one stays open");

        for c in [&mut other, &mut near] {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// A leftover mirror-like process (`…_assets.py`) holding a TCP and a UDP port is
    /// stopped; an unrelated listener is reported and left running.
    #[test]
    fn clears_server_ports_only() {
        let path = fresh_path(&[]);
        let dir = std::env::temp_dir().join(format!("ports-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let listen = |file: &str, body: &str| {
            let script = dir.join(file);
            std::fs::write(&script, body).unwrap();
            let mut c = command("python", &path);
            c.arg(&script).stdout(Stdio::null()).stderr(Stdio::null());
            c.spawn().expect("python")
        };
        let ours = listen("fake_assets.py", "import socket,time\nt=socket.socket();t.bind(('127.0.0.1',39871));t.listen()\ntime.sleep(60)\n");
        let mut ours_udp = listen(
            "udp_assets.py",
            "import socket,time\nu=socket.socket(type=socket.SOCK_DGRAM);u.bind(('127.0.0.1',39872))\ntime.sleep(60)\n",
        );
        let mut other = listen("other.py", "import socket,time\nt=socket.socket();t.bind(('127.0.0.1',39873));t.listen()\ntime.sleep(60)\n");
        std::thread::sleep(Duration::from_secs(2));

        let result = clear_ports(&[(39871, false), (39872, true), (39873, false)], &path);
        let freed: Vec<&str> = result.iter().filter_map(|o| if let PortOwner::Freed { port, .. } = o { Some(port.as_str()) } else { None }).collect();
        let busy: Vec<&str> = result.iter().filter_map(|o| if let PortOwner::Busy { port, .. } = o { Some(port.as_str()) } else { None }).collect();
        assert!(freed.contains(&"39871/tcp") && freed.contains(&"39872/udp"), "freed {freed:?}");
        assert_eq!(busy, vec!["39873/tcp"]);
        let mut ours = ours;
        assert!(ours.try_wait().unwrap().is_some(), "server-like process still running");
        assert!(ours_udp.try_wait().unwrap().is_some(), "UDP server-like process still running");
        assert!(other.try_wait().unwrap().is_none(), "unrelated listener was stopped");
        let _ = other.kill();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A script that leaves a background process holding its output pipe (like
    /// play.ps1 starting the servers) must still count as finished when it exits.
    #[test]
    fn returns_when_script_exits_even_if_child_holds_pipe() {
        let path = std::env::var("PATH").unwrap_or_default();
        let mut c = command("cmd.exe", &path);
        c.args(["/c", "start /b ping -n 20 127.0.0.1 >nul & echo launched"]);
        let started = Instant::now();
        let out = stream(c, |_| {}).expect("runs");
        assert!(started.elapsed() < Duration::from_secs(6), "waited {:?} for the child", started.elapsed());
        assert_eq!(out.code, 0);
        assert!(out.tail.iter().any(|l| l.contains("launched")));
    }
}
