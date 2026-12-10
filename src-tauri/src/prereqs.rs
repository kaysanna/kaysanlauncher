//! Tools the servers need to build and run: Git, Zig 0.16.0, Python 3.9+, Node 22+.

use crate::procs;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const ZIG_VERSION: &str = "0.16.0";
const ZIG_URL: &str = "https://ziglang.org/download/0.16.0/zig-x86_64-windows-0.16.0.zip";
/// From https://ziglang.org/download/index.json, the same pin Azurepro's installer uses.
const ZIG_SHA256: &str = "68659eb5f1e4eb1437a722f1dd889c5a322c9954607f5edcf337bc3684a75a7e";

#[derive(Serialize, Clone)]
pub struct Prereq {
    pub id: &'static str,
    pub name: &'static str,
    pub purpose: &'static str,
    pub required: bool,
    pub found: Option<String>,
    pub ok: bool,
    pub problem: Option<String>,
}

pub fn managed_zig_dir(tools: &Path) -> PathBuf {
    tools.join(format!("zig-{ZIG_VERSION}"))
}

fn version_of(program: &str, args: &[&str], path_env: &str) -> Option<String> {
    let mut c = procs::command(program, path_env);
    c.args(args);
    let out = procs::capture(&mut c).ok()?;
    if out.code != 0 {
        return None;
    }
    let text = if out.stdout.is_empty() { out.stderr } else { out.stdout };
    Some(text.lines().next().unwrap_or("").trim().to_string()).filter(|s| !s.is_empty())
}

fn numbers(text: &str) -> Vec<u32> {
    text.split(|c: char| !c.is_ascii_digit()).filter_map(|n| n.parse().ok()).collect()
}

/// Path of a usable zig.exe: the launcher's own copy first, then PATH.
pub fn zig_exe(tools: &Path, path_env: &str) -> Option<PathBuf> {
    let managed = managed_zig_dir(tools).join("zig.exe");
    if managed.exists() {
        return Some(managed);
    }
    let mut c = procs::command("where.exe", path_env);
    c.arg("zig");
    let out = procs::capture(&mut c).ok()?;
    for line in out.stdout.lines() {
        let p = PathBuf::from(line.trim());
        if version_of(&p.display().to_string(), &["version"], path_env).as_deref() == Some(ZIG_VERSION) {
            return Some(p);
        }
    }
    None
}

pub fn check(tools: &Path, path_env: &str) -> Vec<Prereq> {
    let mut list = Vec::new();

    let git = version_of("git", &["--version"], path_env);
    list.push(Prereq {
        id: "git",
        name: "Git",
        purpose: "Downloads and updates the servers",
        required: true,
        ok: git.is_some(),
        problem: None,
        found: git,
    });

    let zig = zig_exe(tools, path_env);
    let any_zig = version_of("zig", &["version"], path_env);
    list.push(Prereq {
        id: "zig",
        name: "Zig 0.16.0",
        purpose: "Compiles the servers and client patches",
        required: true,
        ok: zig.is_some(),
        problem: match (&zig, &any_zig) {
            (None, Some(v)) => Some(format!("Found Zig {v}; exactly {ZIG_VERSION} is required")),
            _ => None,
        },
        found: zig.map(|_| ZIG_VERSION.to_string()),
    });

    // `path_env` already has a working Python first (see `python_exe`), so this asks for exactly
    // what the build scripts will run: if the check passes, they find it too.
    let py = version_of("python", &["-c", "import sys;print('Python',sys.version.split()[0])"], path_env);
    let py_ok = py.as_ref().map(|v| {
        let n = numbers(v);
        n.first() == Some(&3) && n.get(1).copied().unwrap_or(0) >= 9
    });
    list.push(Prereq {
        id: "python",
        name: "Python 3.9+",
        purpose: "Generates client resources and runs the asset mirror",
        required: true,
        ok: py_ok == Some(true),
        problem: if py_ok == Some(false) { Some("Python 3.9 or newer is required".into()) } else { None },
        found: py,
    });

    let node = version_of("node", &["--version"], path_env);
    let node_ok = node.as_ref().map(|v| numbers(v).first().copied().unwrap_or(0) >= 22);
    list.push(Prereq {
        id: "node",
        name: "Node.js 22+",
        purpose: "Combat log exports (optional)",
        required: false,
        ok: node_ok == Some(true),
        problem: if node_ok == Some(false) { Some("Node.js 22 or newer is needed".into()) } else { None },
        found: node,
    });
    list
}

/// A working `python.exe` (3.9+), wherever it's installed: the one used last time if it still
/// runs, else PATH, whatever the `py` command uses, the registry, then the usual folders.
///
/// The servers' scripts run the first `python.exe` on PATH. On many PCs that's the Microsoft
/// Store alias, which isn't Python, and the real one is off PATH or only reachable through
/// `py`. The launcher puts this one's folder first on the PATH it gives every script.
pub fn python_exe(remembered: Option<&Path>, path_env: &str) -> Option<PathBuf> {
    remembered.filter(|exe| present(exe) && python_works(exe, path_env)).map(Path::to_path_buf).or_else(|| find_python(path_env))
}

fn find_python(path_env: &str) -> Option<PathBuf> {
    let on_path = std::env::split_paths(path_env).filter(|d| d.is_absolute()).map(|d| d.join("python.exe"));
    on_path
        .chain(std::iter::once_with(|| python_from_py(path_env)).flatten())
        .chain(std::iter::once_with(|| registered_pythons(path_env)).flatten())
        .chain(std::iter::once_with(usual_pythons).flatten())
        .find(|exe| present(exe) && python_works(exe, path_env))
}

/// Like `exists`, but also true for Store aliases, which can't be opened as files.
fn present(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

fn python_works(exe: &Path, path_env: &str) -> bool {
    let mut c = procs::command(&exe.display().to_string(), path_env);
    c.args(["-c", "import sys;print('kl-ok' if sys.version_info>=(3,9) else 'kl-old')"]);
    procs::capture(&mut c).is_ok_and(|o| o.code == 0 && o.stdout == "kl-ok")
}

/// The interpreter behind `py -3` (or a `python.bat` shim, e.g. pyenv's).
fn python_from_py(path_env: &str) -> Vec<PathBuf> {
    let ask = "import sys;print(sys.executable)";
    [("py", vec!["-3", "-c", ask]), ("cmd.exe", vec!["/d", "/c", "python", "-c", ask])]
        .into_iter()
        .filter_map(|(program, args)| {
            let mut c = procs::command(program, path_env);
            // Only look: Python's install manager would otherwise start a download here.
            c.env("PYTHON_MANAGER_AUTOMATIC_INSTALL", "false").env("PYTHONUTF8", "1").args(args);
            let out = procs::capture(&mut c).ok().filter(|o| o.code == 0)?;
            let exe = PathBuf::from(out.stdout.lines().last()?.trim());
            exe.is_absolute().then(|| exe.with_file_name("python.exe"))
        })
        .collect()
}

/// Installs listed under `Software\Python`, as every standard installer does (PEP 514).
fn registered_pythons(path_env: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for key in [r"HKCU\Software\Python", r"HKLM\Software\Python", r"HKLM\Software\WOW6432Node\Python"] {
        let mut c = procs::command("reg.exe", path_env);
        c.args(["query", key, "/s"]);
        let Ok(out) = procs::capture(&mut c) else { continue };
        // `    <name>    REG_SZ    <value>`; install folders are the values that hold a python.exe.
        for value in out.stdout.lines().filter_map(|l| l.split_once("REG_SZ")).map(|(_, v)| v.trim()) {
            let exe = Path::new(value).join("python.exe");
            if Path::new(value).is_absolute() && present(&exe) {
                found.push(exe);
            }
        }
    }
    newest_first(found)
}

fn usual_pythons() -> Vec<PathBuf> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let (local, home) = (var("LOCALAPPDATA"), var("USERPROFILE"));
    let roots = [
        local.as_ref().map(|p| p.join(r"Programs\Python")),
        local.as_ref().map(|p| p.join("Python")),
        var("ProgramFiles"),
        var("ProgramFiles(x86)"),
        var("SystemDrive").map(|p| p.join(r"\")),
        var("ProgramData"),
        var("APPDATA").map(|p| p.join(r"uv\python")),
        home.as_ref().map(|p| p.join(r".pyenv\pyenv-win\versions")),
        home.as_ref().map(|p| p.join(r"scoop\apps\python")),
        home,
    ];
    let mut found = Vec::new();
    for root in roots.into_iter().flatten() {
        let Ok(dirs) = std::fs::read_dir(root) else { continue };
        found.extend(dirs.flatten().map(|d| d.path().join("python.exe")).filter(|exe| present(exe)));
    }
    newest_first(found)
}

fn newest_first(mut list: Vec<PathBuf>) -> Vec<PathBuf> {
    // `Python39`, `Python313` and `3.13.1` all sort by version once the dots are dropped
    // and the leading 3 is taken as the major number.
    list.sort_by_key(|exe| {
        let name = exe.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let n = numbers(&name);
        let minor = match n.as_slice() {
            [3, minor, ..] => *minor,
            [joined, ..] => joined.to_string().strip_prefix('3').and_then(|m| m.parse().ok()).unwrap_or(0),
            [] => 0,
        };
        std::cmp::Reverse(minor)
    });
    list
}

pub fn winget_id(id: &str) -> Option<&'static str> {
    match id {
        "git" => Some("Git.Git"),
        "python" => Some("Python.Python.3.13"),
        "node" => Some("OpenJS.NodeJS.LTS"),
        _ => None,
    }
}

/// PowerShell that downloads the pinned Zig archive, checks its SHA-256 and unpacks it.
pub fn zig_install_script(tools: &Path) -> String {
    let dest = managed_zig_dir(tools);
    let tools = tools.display().to_string().replace('\'', "''");
    let dest = dest.display().to_string().replace('\'', "''");
    format!(
        r#"$ErrorActionPreference='Stop'; $ProgressPreference='SilentlyContinue'
$tools='{tools}'; $dest='{dest}'
New-Item -ItemType Directory -Force $tools | Out-Null
$zip=Join-Path $tools 'zig-download.zip'; $stage=Join-Path $tools ('stage-'+[guid]::NewGuid().ToString('N'))
Write-Host 'Downloading Zig {ZIG_VERSION} from ziglang.org ...'
Invoke-WebRequest -UseBasicParsing -Uri '{ZIG_URL}' -OutFile $zip
$hash=(Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
if($hash -ne '{ZIG_SHA256}'){{ Remove-Item -LiteralPath $zip; throw "Checksum mismatch: $hash" }}
Write-Host 'Checksum verified. Unpacking ...'
Expand-Archive -LiteralPath $zip -DestinationPath $stage
$inner=Get-ChildItem -LiteralPath $stage -Directory | Select-Object -First 1
if(Test-Path -LiteralPath $dest){{ Remove-Item -Recurse -Force -LiteralPath $dest }}
Move-Item -LiteralPath $inner.FullName -Destination $dest
Remove-Item -Recurse -Force -LiteralPath $stage; Remove-Item -LiteralPath $zip
Write-Host "Zig {ZIG_VERSION} installed to $dest""#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn first_python(path_env: &str) -> String {
        let mut c = procs::command("powershell.exe", path_env);
        c.args(["-NoProfile", "-Command", "(Get-Command python.exe -CommandType Application | Select-Object -First 1).Source"]);
        procs::capture(&mut c).unwrap().stdout
    }

    /// A `python.exe` that isn't Python comes first on PATH, as the Microsoft Store alias does.
    #[test]
    fn skips_a_python_that_does_not_run() {
        let dir = std::env::temp_dir().join(format!("kl-fake-python-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sys = PathBuf::from(std::env::var("SystemRoot").unwrap());
        std::fs::copy(sys.join(r"System32\where.exe"), dir.join("python.exe")).unwrap();

        // Real Python elsewhere on PATH, reachable only as `py`, and not on PATH at all.
        let system = format!(r"{0}\System32;{0}\System32\WindowsPowerShell\v1.0", sys.display());
        for rest in [std::env::var("PATH").unwrap(), format!("{};{system}", sys.display()), system] {
            let broken = format!("{};{rest}", dir.display());
            assert_eq!(Path::new(&first_python(&broken)), dir.join("python.exe"));
            let exe = find_python(&broken).expect("a working Python");
            assert!(!exe.starts_with(&dir), "picked the fake: {}", exe.display());
            let fixed = procs::first_on_path(exe.parent().unwrap(), &broken);
            assert_eq!(Path::new(&first_python(&fixed)), exe);
            // Remembered while it runs; searched for again once it's gone or broken.
            assert_eq!(python_exe(Some(&exe), &broken).as_ref(), Some(&exe));
            for lost in [dir.join("gone").join("python.exe"), dir.join("python.exe")] {
                assert_eq!(python_exe(Some(&lost), &broken).as_ref(), Some(&exe));
            }
            let list = check(&dir, &fixed);
            assert!(list.iter().any(|p| p.id == "python" && p.ok));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn newest_python_comes_first() {
        let order = |names: &[&str]| newest_first(names.iter().map(|n| PathBuf::from(format!(r"C:\{n}\python.exe"))).collect());
        let sorted = order(&["Python39", "Python313", "Python310-32", "3.12.4", "pythoncore-3.14-64", "miniconda3"]);
        let names: Vec<String> = sorted.iter().map(|p| p.parent().unwrap().file_name().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(names, ["pythoncore-3.14-64", "Python313", "3.12.4", "Python310-32", "Python39", "miniconda3"]);
    }
}
