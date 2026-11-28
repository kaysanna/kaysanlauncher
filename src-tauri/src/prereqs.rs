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

    // The Microsoft Store alias in WindowsApps opens the Store instead of running Python.
    let py = version_of("python", &["-c", "import sys;print('Python',sys.version.split()[0])"], path_env)
        .or_else(|| version_of("py", &["-3", "--version"], path_env));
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
