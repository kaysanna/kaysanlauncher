//! Native Linux process helpers and Wine-aware execution.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

pub fn command(program: &str, path_env: &str) -> Command {
    let mut cmd = if program.eq_ignore_ascii_case("powershell.exe") {
        Command::new("pwsh")
    } else if program.to_ascii_lowercase().ends_with(".exe") {
        let mut cmd = Command::new(wine_program());
        cmd.arg(program);
        cmd
    } else if program == "python"
        && !program_on_path(program, path_env)
        && program_on_path("python3", path_env)
    {
        Command::new("python3")
    } else {
        Command::new(program)
    };
    cmd.env("PATH", path_env)
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("WINEDEBUG", "-all")
        .stdin(Stdio::null());
    cmd
}

pub fn wine_program() -> OsString {
    wine_program_from(std::env::var_os("KAYSAN_WINE"))
}

fn wine_program_from(configured: Option<OsString>) -> OsString {
    configured
        .filter(|program| !program.is_empty())
        .unwrap_or_else(|| OsString::from("wine"))
}

fn program_on_path(program: &str, path_env: &str) -> bool {
    std::env::split_paths(path_env).any(|dir| dir.join(program).is_file())
}

pub fn powershell_file(script: &Path, args: &[String], path_env: &str) -> Command {
    let mut cmd = command("pwsh", path_env);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"]);
    let arguments = args
        .iter()
        .map(|arg| ps_quote(arg))
        .collect::<Vec<_>>()
        .join(", ");
    let invocation = format!(
        "{WINE_PS_BOOTSTRAP}\n$scriptPath = {}\n$scriptArgs = @({})\ntry {{\n    & $scriptPath @scriptArgs\n    if ($null -eq $LASTEXITCODE) {{\n        if ($?) {{ exit 0 }} else {{ exit 1 }}\n    }}\n    exit $LASTEXITCODE\n}} catch {{\n    [Console]::Error.WriteLine($_)\n    exit 1\n}}\n",
        ps_quote(&script.to_string_lossy()),
        arguments
    );
    cmd.arg(invocation);
    cmd
}

pub fn shell_file(script: &Path, args: &[String], path_env: &str) -> Command {
    let mut cmd = command("sh", path_env);
    cmd.arg(script);
    cmd.args(args);
    cmd
}

const WINE_PS_BOOTSTRAP: &str = r#"
function global:Start-Process {
    [CmdletBinding()]
    param(
        [Parameter(Mandatory=$true, Position=0)][string]$FilePath,
        [string[]]$ArgumentList,
        [string]$WorkingDirectory,
        [switch]$PassThru,
        [switch]$Wait,
        [switch]$NoNewWindow,
        [switch]$LoadUserProfile,
        [string]$WindowStyle,
        [string]$RedirectStandardInput,
        [string]$RedirectStandardOutput,
        [string]$RedirectStandardError,
        [switch]$UseNewEnvironment,
        [string]$Verb
    )
    if ($FilePath.EndsWith('.exe', [StringComparison]::OrdinalIgnoreCase)) {
        $nativeProgram = $env:KAYSAN_WINE
        if ([string]::IsNullOrWhiteSpace($nativeProgram)) { $nativeProgram = 'wine' }
        $nativeArgs = @($FilePath) + @($ArgumentList)
        if ([IO.Path]::GetFileName($FilePath) -match '^(powershell|pwsh)\.exe$') {
            $nativeProgram = 'pwsh'
            $nativeArgs = @($ArgumentList)
        }
        $native = @{ FilePath = $nativeProgram; ArgumentList = $nativeArgs }
        if ($WorkingDirectory) { $native.WorkingDirectory = $WorkingDirectory }
        if ($PassThru) { $native.PassThru = $true }
        if ($Wait) { $native.Wait = $true }
        if ($NoNewWindow) { $native.NoNewWindow = $true }
        if ($RedirectStandardInput) { $native.RedirectStandardInput = $RedirectStandardInput }
        if ($RedirectStandardOutput) { $native.RedirectStandardOutput = $RedirectStandardOutput }
        if ($RedirectStandardError) { $native.RedirectStandardError = $RedirectStandardError }
        if ($UseNewEnvironment) { $native.UseNewEnvironment = $true }
        return Microsoft.PowerShell.Management\Start-Process @native
    }
    return Microsoft.PowerShell.Management\Start-Process @PSBoundParameters
}
"#;

fn ps_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

pub fn wine_prefix(client: &Path) -> Option<PathBuf> {
    client.ancestors().find_map(|path| {
        (path.file_name().is_some_and(|name| name == "drive_c") && path.parent().is_some())
            .then(|| path.parent().unwrap().to_path_buf())
    })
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
    pub tail: Vec<String>,
}

pub fn stream(cmd: Command, on_line: impl FnMut(&str)) -> Result<Streamed, String> {
    stream_until(cmd, &|| false, on_line)
}

pub fn stream_until(
    mut cmd: Command,
    cancelled: &dyn Fn() -> bool,
    mut on_line: impl FnMut(&str),
) -> Result<Streamed, String> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Could not start {:?}: {e}", cmd.get_program()))?;
    let (tx, rx) = mpsc::channel::<String>();
    let mut readers = Vec::new();
    for pipe in [
        child
            .stdout
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
        child
            .stderr
            .take()
            .map(|p| Box::new(p) as Box<dyn Read + Send>),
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
    let status = loop {
        if cancelled() {
            let _ = child.kill();
            break child.wait().map_err(|e| e.to_string())?;
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => push(line, &mut tail),
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                break child.wait().map_err(|e| e.to_string())?
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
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
    Ok(Streamed {
        code: status.code().unwrap_or(-1),
        tail: tail.into(),
    })
}

fn read_lines(mut pipe: Box<dyn Read + Send>, tx: mpsc::Sender<String>) {
    let mut buf = [0u8; 4096];
    let mut pending = Vec::new();
    loop {
        let n = match pipe.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &byte in &buf[..n] {
            if byte == b'\n' || byte == b'\r' {
                flush(&mut pending, &tx);
            } else {
                pending.push(byte);
            }
        }
    }
    flush(&mut pending, &tx);
}

fn flush(pending: &mut Vec<u8>, tx: &mpsc::Sender<String>) {
    if pending.is_empty() {
        return;
    }
    let line = String::from_utf8_lossy(pending).trim().to_string();
    pending.clear();
    if !line.is_empty() {
        let _ = tx.send(line);
    }
}

pub fn fresh_path(extra_first: &[&Path]) -> String {
    let mut parts: Vec<PathBuf> = extra_first.iter().map(|p| p.to_path_buf()).collect();
    for path in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        if path.as_os_str().is_empty() || parts.iter().any(|p| p == &path) {
            continue;
        }
        parts.push(path);
    }
    std::env::join_paths(parts)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

pub fn first_on_path(dir: &Path, path_env: &str) -> String {
    let mut parts = vec![dir.to_path_buf()];
    parts.extend(std::env::split_paths(path_env).filter(|p| p != dir));
    std::env::join_paths(parts)
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

#[derive(Clone)]
struct Process {
    pid: u32,
    name: String,
    exe: PathBuf,
    cmdline: String,
    args: Vec<String>,
}

fn processes() -> Vec<Process> {
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse().ok()?;
            let base = entry.path();
            let name = std::fs::read_to_string(base.join("comm"))
                .ok()?
                .trim()
                .to_string();
            let exe = std::fs::read_link(base.join("exe")).unwrap_or_default();
            let bytes = std::fs::read(base.join("cmdline")).unwrap_or_default();
            let args: Vec<String> = bytes
                .split(|byte| *byte == 0)
                .filter(|arg| !arg.is_empty())
                .map(|arg| String::from_utf8_lossy(arg).into_owned())
                .collect();
            let cmdline = args.join(" ");
            Some(Process {
                pid,
                name,
                exe,
                cmdline,
                args,
            })
        })
        .collect()
}

fn normalized(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_lowercase()
}

fn inside(path: &str, root: &str) -> bool {
    path.strip_prefix(root)
        .is_some_and(|suffix| suffix.starts_with('/'))
}

pub fn running_under(dir: &Path, _path_env: &str) -> Vec<String> {
    let root = normalized(dir);
    processes()
        .into_iter()
        .filter(|p| {
            inside(&normalized(&p.exe), &root)
                || p.args
                    .iter()
                    .any(|arg| inside(&normalized(Path::new(arg)), &root))
        })
        .map(|p| p.name)
        .collect()
}

fn image_paths(image: &str) -> Vec<(u32, PathBuf)> {
    let want = image.to_lowercase();
    processes()
        .into_iter()
        .filter_map(|p| {
            let matching_arg = p.args.iter().find(|arg| {
                Path::new(arg)
                    .file_name()
                    .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case(&want))
            })?;
            Some((p.pid, PathBuf::from(matching_arg)))
        })
        .collect()
}

pub fn game_running(image: &str, folder: Option<&str>) -> bool {
    let Some(folder) = folder.filter(|f| !f.trim().is_empty()) else {
        return false;
    };
    let root = normalized(Path::new(folder));
    image_paths(image)
        .iter()
        .any(|(_, exe)| inside(&normalized(exe), &root))
}

pub fn game_pid(image: &str, folder: &str) -> Option<u32> {
    let root = normalized(Path::new(folder));
    image_paths(image)
        .into_iter()
        .find(|(_, exe)| inside(&normalized(exe), &root))
        .map(|(pid, _)| pid)
}

pub enum PortOwner {
    Freed {
        port: String,
        name: String,
        pid: u32,
    },
    Busy {
        port: String,
        name: String,
        path: String,
    },
}

fn ss_listeners() -> Vec<(String, Option<u32>)> {
    let Ok(out) = Command::new("ss").args(["-H", "-lntup"]).output() else {
        return proc_listeners();
    };
    if !out.status.success() {
        return proc_listeners();
    }
    let mut found: Vec<(String, Option<u32>)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let cols: Vec<&str> = line.split_whitespace().collect();
            let port = cols.get(4)?.rsplit(':').next()?.parse::<u16>().ok()?;
            let pid = line
                .split("pid=")
                .nth(1)
                .and_then(|s| s.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok());
            Some((
                format!(
                    "{port}/{}",
                    if cols.first() == Some(&"udp") {
                        "udp"
                    } else {
                        "tcp"
                    }
                ),
                pid,
            ))
        })
        .collect();
    if found.iter().any(|(_, pid)| pid.is_none()) {
        found.extend(proc_listeners());
    }
    found
}

fn proc_listeners() -> Vec<(String, Option<u32>)> {
    let mut sockets = Vec::new();
    for (file, protocol, state) in [
        ("/proc/net/tcp", "tcp", "0A"),
        ("/proc/net/tcp6", "tcp", "0A"),
        ("/proc/net/udp", "udp", "07"),
        ("/proc/net/udp6", "udp", "07"),
    ] {
        let Ok(contents) = std::fs::read_to_string(file) else {
            continue;
        };
        for line in contents.lines().skip(1) {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.get(3) != Some(&state) {
                continue;
            }
            let Some(port) = fields
                .get(1)
                .and_then(|addr| addr.rsplit(':').next())
                .and_then(|p| u16::from_str_radix(p, 16).ok())
            else {
                continue;
            };
            let Some(inode) = fields.get(9) else {
                continue;
            };
            sockets.push((format!("{port}/{protocol}"), (*inode).to_string()));
        }
    }
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(fds) = std::fs::read_dir(entry.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(target) = std::fs::read_link(fd.path()) else {
                continue;
            };
            let target = target.to_string_lossy();
            let Some(inode) = target
                .strip_prefix("socket:[")
                .and_then(|s| s.strip_suffix(']'))
            else {
                continue;
            };
            found.extend(
                sockets
                    .iter()
                    .filter(|(_, socket)| *socket == inode)
                    .map(|(port, _)| (port.clone(), Some(pid))),
            );
        }
    }
    found
}

pub fn clear_ports(ports: &[(u16, bool)], _path_env: &str) -> Vec<PortOwner> {
    let listeners = ss_listeners();
    let procs = processes();
    let mut owners = Vec::new();
    for (port, udp) in ports {
        let spec = format!("{port}/{}", if *udp { "udp" } else { "tcp" });
        for (_, pid) in listeners.iter().filter(|(p, _)| p == &spec) {
            let Some(proc) = pid.and_then(|pid| procs.iter().find(|p| p.pid == pid)) else {
                owners.push(PortOwner::Busy {
                    port: spec.clone(),
                    name: "unknown process".into(),
                    path: String::new(),
                });
                continue;
            };
            let name = proc.name.to_lowercase();
            let command = proc.cmdline.to_lowercase();
            let executable = proc.exe.to_string_lossy().to_lowercase();
            let private = name.starts_with("remielle-")
                || name.starts_with("zetsa-")
                || command.contains("_assets.py")
                || executable.contains("/kaysanrooms/")
                || executable.contains("/azurepro/")
                || command.contains("/kaysanrooms/")
                || command.contains("/azurepro/");
            if private
                && Command::new("kill")
                    .args(["-TERM", &proc.pid.to_string()])
                    .status()
                    .is_ok_and(|s| s.success())
            {
                owners.push(PortOwner::Freed {
                    port: spec.clone(),
                    name: proc.name.clone(),
                    pid: proc.pid,
                });
            } else {
                owners.push(PortOwner::Busy {
                    port: spec.clone(),
                    name: proc.name.clone(),
                    path: proc.exe.display().to_string(),
                });
            }
        }
    }
    if owners
        .iter()
        .any(|owner| matches!(owner, PortOwner::Freed { .. }))
    {
        thread::sleep(Duration::from_millis(700));
    }
    owners
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wine_prefix_is_detected_from_lutris_drive_c_path() {
        let client =
            Path::new("/home/test/Games/kaysan/prefix/drive_c/Program Files/Game/Game.exe");
        assert_eq!(
            wine_prefix(client),
            Some(PathBuf::from("/home/test/Games/kaysan/prefix"))
        );
    }

    #[test]
    fn linux_paths_are_prepended_without_windows_separators() {
        let path = first_on_path(Path::new("/opt/kaysan/tools"), "/usr/bin:/bin");
        assert!(path.starts_with("/opt/kaysan/tools:"));
    }

    #[test]
    fn powershell_scripts_are_quoted_and_windows_exes_use_wine() {
        let script = powershell_file(
            Path::new("/tmp/a'b.ps1"),
            &["arg' with space".into()],
            "/usr/bin:/bin",
        );
        let invocation = script.get_args().last().unwrap().to_string_lossy();
        assert!(invocation.contains("'/tmp/a''b.ps1'"));
        assert!(invocation.contains("'arg'' with space'"));
        assert!(invocation.contains("$nativeProgram = 'pwsh'"));
        assert_eq!(script.get_program(), "pwsh");

        let exe = command("/tmp/a game.exe", "/usr/bin:/bin");
        assert_eq!(exe.get_program(), wine_program());
        assert_eq!(exe.get_args().next().unwrap(), "/tmp/a game.exe");
    }

    #[test]
    fn wine_program_uses_nonempty_override_or_defaults_to_wine() {
        assert_eq!(wine_program_from(None), OsString::from("wine"));
        assert_eq!(
            wine_program_from(Some(OsString::new())),
            OsString::from("wine")
        );
        assert_eq!(
            wine_program_from(Some(OsString::from("/path/to/GE Proton/bin/wine"))),
            OsString::from("/path/to/GE Proton/bin/wine")
        );
    }

    #[test]
    fn powershell_bootstrap_uses_configured_wine_program() {
        let script = powershell_file(Path::new("/tmp/run.ps1"), &[], "/usr/bin:/bin");
        let invocation = script.get_args().last().unwrap().to_string_lossy();
        assert!(invocation.contains("$nativeProgram = $env:KAYSAN_WINE"));
        assert!(invocation.contains("$nativeProgram = 'wine'"));
    }

    #[test]
    fn shell_scripts_run_directly_with_arguments() {
        let script = shell_file(
            Path::new("/tmp/build.sh"),
            &["-Zig".into(), "/tmp/zig".into()],
            "/usr/bin:/bin",
        );
        assert_eq!(script.get_program(), "sh");
        let args: Vec<_> = script
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, vec!["/tmp/build.sh", "-Zig", "/tmp/zig"]);
    }

    #[test]
    fn game_detection_is_scoped_to_the_selected_wine_prefix() {
        let root = std::env::temp_dir().join(format!("kaysan-game-process-{}", std::process::id()));
        let selected = root.join("selected prefix/drive_c/Game");
        let other = root.join("other/drive_c/Game");
        std::fs::create_dir_all(&selected).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let image = "KaysanLinuxGame.exe";
        let spawn = |path: &Path| {
            Command::new("python3")
                .args(["-c", "import time; time.sleep(30)", path.to_str().unwrap()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut unrelated = spawn(&other.join(image));
        thread::sleep(Duration::from_millis(100));
        let selected_str = selected.display().to_string();
        assert!(!game_running(image, Some(&selected_str)));
        let mut chosen = spawn(&selected.join(image));
        thread::sleep(Duration::from_millis(100));
        assert!(game_running(image, Some(&selected_str)));
        chosen.kill().unwrap();
        let _ = chosen.wait();
        thread::sleep(Duration::from_millis(50));
        assert!(!game_running(image, Some(&selected_str)));
        unrelated.kill().unwrap();
        let _ = unrelated.wait();
        let _ = std::fs::remove_dir_all(root);
    }
}
