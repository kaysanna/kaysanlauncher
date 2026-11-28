//! Git operations on a launcher-owned checkout.

use crate::procs;
use serde::Serialize;
use std::path::Path;

#[derive(Serialize, Clone, Default)]
pub struct RepoStatus {
    pub installed: bool,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub head_subject: Option<String>,
    pub head_date: Option<String>,
    /// Commits on the remote branch that are not checked out (as of the last fetch).
    pub behind: u32,
    /// Local commits the remote does not have; a fast-forward update is impossible.
    pub ahead: u32,
    /// Tracked files changed locally.
    pub dirty: bool,
}

fn git(dir: &Path, path_env: &str, args: &[&str]) -> Result<String, String> {
    let mut c = procs::command("git", path_env);
    c.arg("-C").arg(dir).args(args);
    let out = procs::capture(&mut c)?;
    if out.code != 0 {
        let msg = if out.stderr.is_empty() { out.stdout } else { out.stderr };
        return Err(format!("git {}: {}", args.join(" "), msg));
    }
    Ok(out.stdout)
}

pub fn is_repo(dir: &Path) -> bool {
    dir.join(".git").exists()
}

pub fn status(dir: &Path, branch_hint: &str, path_env: &str) -> RepoStatus {
    if !is_repo(dir) {
        return RepoStatus::default();
    }
    let mut s = RepoStatus { installed: true, ..Default::default() };
    s.branch = git(dir, path_env, &["rev-parse", "--abbrev-ref", "HEAD"]).ok();
    if let Ok(line) = git(dir, path_env, &["log", "-1", "--format=%h%x1f%s%x1f%cI"]) {
        let mut it = line.split('\u{1f}');
        s.head = it.next().map(str::to_string);
        s.head_subject = it.next().map(str::to_string);
        s.head_date = it.next().map(str::to_string);
    }
    let branch = s.branch.clone().unwrap_or_else(|| branch_hint.to_string());
    if let Ok(counts) =
        git(dir, path_env, &["rev-list", "--left-right", "--count", &format!("HEAD...origin/{branch}")])
    {
        let mut it = counts.split_whitespace();
        s.ahead = it.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        s.behind = it.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    }
    s.dirty = git(dir, path_env, &["status", "--porcelain", "--untracked-files=no"])
        .map(|o| !o.is_empty())
        .unwrap_or(false);
    s
}

#[derive(Serialize, Clone)]
pub struct Commit {
    pub hash: String,
    pub subject: String,
    pub date: String,
    /// On GitLab but not installed yet.
    pub incoming: bool,
}

/// Latest commits on the remote branch; the first `behind` of them are incoming.
pub fn recent(dir: &Path, branch: &str, behind: u32, ahead: u32, path_env: &str) -> Vec<Commit> {
    if !is_repo(dir) {
        return Vec::new();
    }
    let reference = format!("origin/{branch}");
    let out = git(dir, path_env, &["log", "-n", "8", "--format=%h%x1f%s%x1f%cI", &reference])
        .or_else(|_| git(dir, path_env, &["log", "-n", "8", "--format=%h%x1f%s%x1f%cI", "HEAD"]))
        .unwrap_or_default();
    out.lines()
        .enumerate()
        .filter_map(|(i, line)| {
            let mut it = line.split('\u{1f}');
            Some(Commit {
                hash: it.next()?.to_string(),
                subject: it.next()?.to_string(),
                date: it.next().unwrap_or("").to_string(),
                incoming: ahead == 0 && (i as u32) < behind,
            })
        })
        .collect()
}

pub fn full_head(dir: &Path, path_env: &str) -> Option<String> {
    git(dir, path_env, &["rev-parse", "HEAD"]).ok()
}

/// Streamed git command (clone, fetch, pull…) with progress lines.
pub fn run(dir: Option<&Path>, path_env: &str, args: &[&str], on_line: &mut dyn FnMut(&str)) -> Result<(), String> {
    let mut c = procs::command("git", path_env);
    if let Some(d) = dir {
        c.arg("-C").arg(d);
    }
    c.args(args);
    let out = procs::stream(c, |l| on_line(l))?;
    if out.code != 0 {
        let last = out.tail.iter().rev().find(|l| !l.trim().is_empty()).cloned().unwrap_or_default();
        return Err(format!("git {} failed: {last}", args.first().unwrap_or(&"")));
    }
    Ok(())
}
