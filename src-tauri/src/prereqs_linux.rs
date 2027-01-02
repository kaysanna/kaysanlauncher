//! Native Linux tools required to build and run the server checkouts.

use crate::procs;
use serde::Serialize;
use std::path::{Path, PathBuf};

pub const ZIG_VERSION: &str = "0.16.0";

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
    let mut cmd = procs::command(program, path_env);
    cmd.args(args);
    let out = procs::capture(&mut cmd).ok()?;
    if out.code != 0 {
        return None;
    }
    let text = if out.stdout.is_empty() {
        out.stderr
    } else {
        out.stdout
    };
    text.lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn numbers(text: &str) -> Vec<u32> {
    text.split(|c: char| !c.is_ascii_digit())
        .filter_map(|n| n.parse().ok())
        .collect()
}

pub fn zig_exe(tools: &Path, path_env: &str) -> Option<PathBuf> {
    let managed = managed_zig_dir(tools).join("zig");
    if managed.is_file()
        && version_of(managed.to_str()?, &["version"], path_env).as_deref() == Some(ZIG_VERSION)
    {
        return Some(managed);
    }
    let path_zig = std::env::split_paths(path_env)
        .map(|dir| dir.join("zig"))
        .find(|p| p.is_file())?;
    (version_of(path_zig.to_str()?, &["version"], path_env).as_deref() == Some(ZIG_VERSION))
        .then_some(path_zig)
}

fn check_tool(
    id: &'static str,
    name: &'static str,
    purpose: &'static str,
    program: &str,
    args: &[&str],
    path_env: &str,
) -> Prereq {
    let found = version_of(program, args, path_env);
    Prereq {
        id,
        name,
        purpose,
        required: true,
        ok: found.is_some(),
        problem: None,
        found,
    }
}

pub fn check(tools: &Path, path_env: &str) -> Vec<Prereq> {
    let git = version_of("git", &["--version"], path_env);
    let zig = zig_exe(tools, path_env);
    let any_zig = version_of("zig", &["version"], path_env);
    let python = version_of("python3", &["--version"], path_env);
    let python_ok = python.as_ref().is_some_and(|v| {
        let n = numbers(v);
        n.first() == Some(&3) && n.get(1).copied().unwrap_or(0) >= 9
    });
    let node = version_of("node", &["--version"], path_env);
    let node_ok = node
        .as_ref()
        .is_some_and(|v| numbers(v).first().copied().unwrap_or(0) >= 22);
    let mut list = vec![
        Prereq {
            id: "git",
            name: "Git",
            purpose: "Downloads and updates the servers",
            required: true,
            ok: git.is_some(),
            problem: None,
            found: git,
        },
        Prereq {
            id: "zig",
            name: "Zig 0.16.0",
            purpose: "Compiles the servers and client patches",
            required: true,
            ok: zig.is_some(),
            problem: match (&zig, &any_zig) {
                (None, Some(v)) => {
                    Some(format!("Found Zig {v}; exactly {ZIG_VERSION} is required"))
                }
                _ => None,
            },
            found: zig.map(|_| ZIG_VERSION.to_string()),
        },
        Prereq {
            id: "python",
            name: "Python 3.9+",
            purpose: "Generates client resources and runs the asset mirror",
            required: true,
            ok: python_ok,
            problem: if python.is_some() && !python_ok {
                Some("Python 3.9 or newer is required".into())
            } else {
                None
            },
            found: python,
        },
        Prereq {
            id: "node",
            name: "Node.js 22+",
            purpose: "Exports combat logs",
            required: true,
            ok: node_ok,
            problem: if node.is_some() && !node_ok {
                Some("Node.js 22 or newer is required".into())
            } else {
                None
            },
            found: node,
        },
    ];
    for p in [
        check_tool(
            "pwsh",
            "PowerShell 7",
            "Runs the server build and play scripts",
            "pwsh",
            &["--version"],
            path_env,
        ),
        check_tool(
            "wine",
            "Wine",
            "Runs Windows game clients and bundled patch tools",
            "wine",
            &["--version"],
            path_env,
        ),
        check_tool(
            "aria2",
            "aria2",
            "Downloads game client updates",
            "aria2c",
            &["--version"],
            path_env,
        ),
    ] {
        list.push(p);
    }
    list
}

pub fn python_exe(remembered: Option<&Path>, path_env: &str) -> Option<PathBuf> {
    remembered
        .filter(|p| python_works(p, path_env))
        .map(Path::to_path_buf)
        .or_else(|| {
            std::env::split_paths(path_env)
                .map(|d| d.join("python3"))
                .find(|p| python_works(p, path_env))
        })
}

fn python_works(exe: &Path, path_env: &str) -> bool {
    let mut command = procs::command(&exe.display().to_string(), path_env);
    command.args([
        "-c",
        "import sys;print('kl-ok' if sys.version_info >= (3,9) else 'kl-old')",
    ]);
    procs::capture(&mut command).is_ok_and(|output| output.code == 0 && output.stdout == "kl-ok")
}

pub fn install_hint(id: &str) -> String {
    let package = match id {
        "git" => "git",
        "python" => "python3",
        "node" => "Node.js 22 or newer",
        "pwsh" => "PowerShell 7 (pwsh)",
        "wine" => "Wine (64-bit)",
        "aria2" => "aria2",
        "zig" => "Zig 0.16.0 for x86_64 Linux",
        _ => return "Unknown tool.".into(),
    };
    format!("Install {package} using your Linux distribution's package manager, then reopen Setup. Zig must be exactly {ZIG_VERSION}; the launcher does not use Windows installers on Linux.")
}
