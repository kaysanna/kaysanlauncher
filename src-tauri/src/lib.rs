mod clients;
mod config;
#[cfg(windows)]
mod conpty;
#[cfg(target_os = "linux")]
#[path = "conpty_linux.rs"]
mod conpty;
mod games;
mod git;
#[cfg(windows)]
mod inject;
#[cfg(target_os = "linux")]
#[path = "inject_linux.rs"]
mod inject;
#[cfg(windows)]
mod logs;
#[cfg(target_os = "linux")]
#[path = "logs_linux.rs"]
mod logs;
#[cfg(windows)]
mod prereqs;
#[cfg(target_os = "linux")]
#[path = "prereqs_linux.rs"]
mod prereqs;
#[cfg(windows)]
mod procs;
#[cfg(target_os = "linux")]
#[path = "procs_linux.rs"]
mod procs;
#[cfg(windows)]
mod selfupdate;
#[cfg(target_os = "linux")]
#[path = "selfupdate_linux.rs"]
mod selfupdate;
mod slim;
mod tcsave;

use config::Config;
use games::GameDef;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, State};

// ───────────────────────────── state ─────────────────────────────

pub struct AppState {
    config: Mutex<Config>,
    config_path: PathBuf,
    default_root: PathBuf,
    tools: PathBuf,
    /// Task key ("azurepro", "kaysanrooms", "setup") -> running action.
    busy: Mutex<HashMap<String, String>>,
    /// Game id -> unix ms of the last successful fetch.
    checked: Mutex<HashMap<String, u64>>,
    path_cache: Mutex<Option<(std::time::Instant, String)>>,
    /// Client download index (GitHub copy once fetched, built-in copy until then).
    index: Mutex<clients::Index>,
    /// Task keys asked to stop (long downloads check this).
    cancel: Mutex<std::collections::HashSet<String>>,
}

type Shared = Arc<AppState>;

impl AppState {
    fn install_root(&self) -> PathBuf {
        self.config.lock().unwrap().install_root.clone().unwrap_or_else(|| self.default_root.clone())
    }
    /// The checkout of the selected branch.
    fn checkout(&self, g: &GameDef) -> PathBuf {
        let branch = self.branch(g);
        self.install_root().join(g.folder(&branch))
    }
    fn branch(&self, g: &GameDef) -> String {
        let cfg = self.config.lock().unwrap();
        cfg.games
            .get(g.id)
            .and_then(|c| c.branch.clone())
            .filter(|b| g.has_branch(b))
            .unwrap_or_else(|| g.default_branch().to_string())
    }
    fn save(&self) -> Result<(), String> {
        self.config.lock().unwrap().save(&self.config_path)
    }
    /// PATH refreshed for the current platform (so installed tools are found),
    /// cached briefly because the status poll calls this every few seconds.
    fn path_env(&self) -> String {
        let mut cache = self.path_cache.lock().unwrap();
        if let Some((at, p)) = cache.as_ref() {
            if at.elapsed().as_secs() < 20 {
                return p.clone();
            }
        }
        let zig = prereqs::managed_zig_dir(&self.tools);
        let p = procs::fresh_path(&[]);
        // Whatever Python is installed, wherever it is, becomes the `python` the scripts run.
        let known = self.config.lock().unwrap().python.clone();
        let python = prereqs::python_exe(known.as_deref(), &p);
        if python.is_some() && python != known {
            self.config.lock().unwrap().python = python.clone();
            let _ = self.save();
        }
        let p = match python.as_deref().and_then(Path::parent) {
            Some(dir) => procs::first_on_path(dir, &p),
            None => p,
        };
        #[cfg(target_os = "linux")]
        let p = {
            let bin = self.tools.join("bin");
            let _ = std::fs::create_dir_all(&bin);
            if let Some(python) = python.as_deref() {
                let shim = bin.join("python");
                if let Ok(target) = std::fs::canonicalize(python) {
                    let link = std::fs::read_link(&shim).ok();
                    let current = link.as_ref().and_then(|path| {
                        let path = if path.is_absolute() {
                            path.to_path_buf()
                        } else {
                            shim.parent()?.join(path)
                        };
                        std::fs::canonicalize(path).ok()
                    });
                    if current.as_deref() != Some(target.as_path()) {
                        if link.is_some() {
                            let _ = std::fs::remove_file(&shim);
                        }
                        if !shim.exists() {
                            let _ = std::os::unix::fs::symlink(target, shim);
                        }
                    }
                }
            }
            procs::first_on_path(&bin, &p)
        };
        let p = procs::first_on_path(&zig, &p);
        *cache = Some((std::time::Instant::now(), p.clone()));
        p
    }
    /// Game folder for the selected branch.
    fn client_path(&self, g: &GameDef) -> Option<String> {
        let branch = self.branch(g);
        let cfg = self.config.lock().unwrap();
        let c = cfg.games.get(g.id)?;
        if g.branch_folders && branch != g.default_branch() {
            c.branch_clients.get(&branch).cloned()
        } else {
            c.client_path.clone()
        }
    }
    fn set_client_path(&self, g: &GameDef, path: String) {
        let branch = self.branch(g);
        let mut cfg = self.config.lock().unwrap();
        let c = cfg.game(g.id);
        if g.branch_folders && branch != g.default_branch() {
            c.branch_clients.insert(branch, path);
        } else {
            c.client_path = Some(path);
        }
    }
    fn slim_saved(&self, g: &GameDef) -> slim::Saved {
        let cfg = self.config.lock().unwrap();
        cfg.games.get(g.id).map(|c| slim::Saved { enabled: c.slim, production: c.production_path.clone(), full_client: c.full_client.clone() }).unwrap_or_default()
    }
    fn game_index(&self, g: &GameDef) -> Option<clients::GameIndex> {
        self.index.lock().unwrap().games.get(g.id).cloned()
    }
    fn refresh_index(&self) {
        if let Ok(i) = clients::fetch_index() {
            *self.index.lock().unwrap() = i;
        }
    }
    fn forget_path(&self) {
        *self.path_cache.lock().unwrap() = None;
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(target_os = "linux")]
fn move_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(error) if error.raw_os_error() == Some(18) => {
            copy_tree(from, to)?;
            std::fs::remove_dir_all(from)
        }
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "linux")]
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    let result = (|| {
        std::fs::create_dir_all(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            let source = entry.path();
            let target = to.join(entry.file_name());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                copy_tree(&source, &target)?;
            } else if kind.is_file() {
                std::fs::copy(&source, &target)?;
            } else if kind.is_symlink() {
                let link = std::fs::read_link(&source)?;
                std::os::unix::fs::symlink(link, target)?;
            } else {
                return Err(std::io::Error::new(std::io::ErrorKind::Unsupported, format!("unsupported file type at {}", source.display())));
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_dir_all(to);
    }
    result
}

// ───────────────────────────── views ─────────────────────────────

#[derive(Serialize)]
struct GameStatus {
    id: &'static str,
    title: &'static str,
    subtitle: String,
    repo: &'static str,
    branches: Vec<games::Branch>,
    path: String,
    branch: String,
    repo_status: git::RepoStatus,
    changes: Vec<git::Commit>,
    save: tcsave::SaveStatus,
    needs_build: bool,
    build_secs: Option<u64>,
    last_checked: Option<u64>,
    running: bool,
    busy: Option<String>,
    client_path: Option<String>,
    client_ok: bool,
    client_hint: String,
    client_marker: &'static str,
    /// Game client version vs what the server needs; None for games without an index entry.
    client_update: Option<clients::ClientUpdate>,
    /// The next client version is downloading.
    preloading: bool,
    /// Extra DLLs loaded into the game when it starts.
    inject: Vec<inject::InjectDll>,
    /// XXMI's ZZMI DLL when XXMI Launcher is installed (kaysanrooms only).
    xxmi: Option<String>,
    /// The slim game client (beta); None for games without one.
    slim: Option<slim::SlimStatus>,
}

#[derive(Serialize)]
struct Settings {
    platform: &'static str,
    install_root: String,
    default_root: String,
    auto_update: bool,
    auto_set_aside: bool,
    compress_logs: bool,
    root_chosen: bool,
    version: String,
}

fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_lowercase().chain(c).collect()).unwrap_or_default()
}

fn client_ok(g: &GameDef, branch: &str, path: Option<&str>) -> bool {
    client_problem(g, branch, path).is_none()
}

/// Why a folder isn't the game folder for this branch, or None when it is.
fn client_problem(g: &GameDef, branch: &str, path: Option<&str>) -> Option<String> {
    let Some(p) = path.map(Path::new) else { return Some("No game folder chosen.".into()) };
    if !p.join(g.client_marker).is_file() {
        return Some(format!("{} wasn't found in that folder.", g.client_marker));
    }
    let b = g.branch_def(branch)?;
    if !b.client_data.is_empty() && !p.join(b.client_data).is_dir() {
        // Name the client this folder does have, when another branch's matches.
        let other = g.branches.iter().find(|o| !o.client_data.is_empty() && p.join(o.client_data).is_dir());
        return Some(match other {
            Some(o) => format!("That's the game folder for the {} branch ({}). The {} branch needs {}.", o.label, lower_first(o.note), b.label, lower_first(b.client_hint)),
            None => format!("{} wasn't found in that folder.", b.client_data),
        });
    }
    None
}

fn build_current(st: &AppState, g: &GameDef, dir: &Path, branch: &str, path_env: &str) -> bool {
    let head = git::full_head(dir, path_env);
    let cfg = st.config.lock().unwrap();
    let Some(c) = cfg.games.get(g.id) else { return false };
    // Settings from before 0.1.15 may list several branches; only a lone entry is trustworthy.
    // Settings from before 0.1.15 may list several branches; only a lone entry is
    // trustworthy, unless each branch has its own checkout.
    let built = if g.branch_folders { c.built.get(branch).cloned() } else { (c.built.len() == 1).then(|| c.built.get(branch).cloned()).flatten() };
    drop(cfg);
    head.is_some() && head == built && dir.join(g.build_marker).exists()
}

fn status_of(st: &AppState, g: &'static GameDef, path_env: &str) -> GameStatus {
    let dir = st.checkout(g);
    let branch = st.branch(g);
    let repo_status = git::status(&dir, &branch, path_env);
    let needs_build = repo_status.installed && !build_current(st, g, &dir, &branch, path_env);
    let installed = repo_status.installed;
    let client_path = st.client_path(g);
    let bdef = g.branch_def(&branch);
    let save = tcsave::status(g, g.tc_for(&branch), &dir);
    let client_is_ok = client_ok(g, &branch, client_path.as_deref());
    // Every lock is taken here, one statement each. Inside the struct below a lock would
    // stay held until the whole struct is built, so a second one would wait forever.
    let inject = st.config.lock().unwrap().games.get(g.id).map(|c| c.inject.clone()).unwrap_or_default();
    let build_secs = st.config.lock().unwrap().games.get(g.id).and_then(|c| c.build_secs);
    let last_checked = st.checked.lock().unwrap().get(g.id).copied();
    let busy = st.busy.lock().unwrap().get(g.id).cloned();
    let preloading = st.busy.lock().unwrap().contains_key(&preload_key(g));
    let gi = st.game_index(g);
    // "{version}" in the labels is the client version the server needs, from the index.
    let fill = |s: &str| s.replace("{version}", gi.as_ref().map(|i| i.current.as_str()).unwrap_or(""));
    let client_dir = client_path.as_deref().filter(|_| client_is_ok).map(Path::new);
    let slim = g.slim.then(|| slim::status(st.slim_saved(g), &dir, client_dir, &st.install_root()));
    let client_update = gi.as_ref().map(|gi| match client_dir {
        Some(c) if slim.as_ref().is_some_and(|s| s.active) => slim::assess(gi, &dir, c),
        _ => clients::assess(gi, client_dir),
    });
    GameStatus {
        id: g.id,
        title: g.title,
        subtitle: fill(bdef.map(|b| b.subtitle).filter(|s| !s.is_empty()).unwrap_or(g.subtitle)),
        repo: g.repo,
        branches: g.branches.to_vec(),
        path: dir.display().to_string(),
        changes: git::recent(&dir, &branch, repo_status.behind, repo_status.ahead, path_env),
        save,
        branch,
        repo_status,
        needs_build,
        build_secs,
        last_checked,
        // Only the copy in the chosen game folder counts: the same game (same exe
        // name, other folder) can stay open. And only once this server is installed;
        // before that it would wrongly show "Playing".
        running: installed && procs::game_running(g.process_name, client_path.as_deref()),
        busy,
        preloading,
        client_ok: client_is_ok,
        client_update,
        client_path,
        client_hint: fill(bdef.map(|b| b.client_hint).filter(|s| !s.is_empty()).unwrap_or(g.client_hint)),
        client_marker: g.client_marker,
        inject,
        xxmi: if g.id == "kaysanrooms" { inject::xxmi_zzmi() } else { None },
        slim,
    }
}

// ───────────────────────────── tasks ─────────────────────────────

#[derive(Serialize, Clone)]
struct TaskEvent {
    key: String,
    action: String,
    state: &'static str,
    phase: Option<String>,
    message: Option<String>,
    /// 0-100 when the task reports real progress (downloads, patching).
    progress: Option<f64>,
    /// e.g. "1.20 / 2.85 GiB · 24.0 MB/s"
    detail: Option<String>,
}

#[derive(Serialize, Clone)]
struct LogEvent {
    key: String,
    line: String,
}

struct Ctx {
    app: AppHandle,
    st: Shared,
    key: String,
    action: String,
    path_env: String,
}

impl Ctx {
    fn log(&self, line: &str) {
        let _ = self.app.emit("log", LogEvent { key: self.key.clone(), line: line.to_string() });
    }
    fn phase(&self, phase: &str, message: &str) {
        self.log(&format!("▸ {message}"));
        let _ = self.app.emit(
            "task",
            TaskEvent {
                key: self.key.clone(),
                action: self.action.clone(),
                state: "running",
                phase: Some(phase.into()),
                message: Some(message.into()),
                progress: None,
                detail: None,
            },
        );
    }
    fn progress(&self, phase: &str, message: &str, pct: f64, detail: String) {
        let _ = self.app.emit(
            "task",
            TaskEvent {
                key: self.key.clone(),
                action: self.action.clone(),
                state: "running",
                phase: Some(phase.into()),
                message: Some(message.into()),
                progress: Some(pct.clamp(0.0, 100.0)),
                detail: Some(detail),
            },
        );
    }
    fn cancelled(&self) -> bool {
        self.st.cancel.lock().unwrap().contains(&self.key)
    }
    fn git(&self, dir: Option<&Path>, args: &[&str]) -> Result<(), String> {
        self.log(&format!("$ git {}", args.join(" ")));
        git::run(dir, &self.path_env, args, &mut |l| self.log(l))
    }
    fn script(&self, g: &GameDef, dir: &Path, script: &str, args: &[String]) -> Result<procs::Streamed, String> {
        #[cfg(target_os = "linux")]
        let (path, mut cmd) = if let Some(shell_script) = g.linux_script(script) {
            let path = dir.join(shell_script);
            if !path.is_file() {
                return Err(format!("{shell_script} is missing from the checkout."));
            }
            self.log(&format!("$ {shell_script} {}", args.join(" ")));
            let cmd = procs::shell_file(&path, args, &self.path_env);
            (path, cmd)
        } else {
            let path = dir.join(script);
            if !path.is_file() {
                return Err(format!("{script} is missing from the checkout."));
            }
            self.log(&format!("$ {script} {}", args.join(" ")));
            let cmd = procs::powershell_file(&path, args, &self.path_env);
            (path, cmd)
        };
        #[cfg(windows)]
        let (path, mut cmd) = {
            let path = dir.join(script);
            if !path.is_file() {
                return Err(format!("{script} is missing from the checkout."));
            }
            self.log(&format!("$ {script} {}", args.join(" ")));
            let cmd = procs::powershell_file(&path, args, &self.path_env);
            (path, cmd)
        };
        if !path.is_file() {
            return Err(format!("{script} is missing from the checkout."));
        }
        #[cfg(target_os = "linux")]
        if script.eq_ignore_ascii_case(g.play_script) {
            if let Some(client) = self.st.client_path(g) {
                if let Some(prefix) = procs::wine_prefix(Path::new(&client)) {
                    cmd.env("WINEPREFIX", &prefix);
                    cmd.env("KAYSAN_WINE_PREFIX", &prefix);
                }
            }
        }
        cmd.current_dir(dir);
        procs::stream(cmd, |l| self.log(l))
    }
}

enum Outcome {
    Done(String),
    /// Stop and ask the user something; `kind` tells the UI which question.
    Confirm(&'static str, String),
}

fn spawn_task(
    app: AppHandle,
    key: &str,
    action: &str,
    work: impl FnOnce(&Ctx) -> Result<Outcome, String> + Send + 'static,
) -> Result<(), String> {
    let st: Shared = app.state::<Shared>().inner().clone();
    {
        let mut busy = st.busy.lock().unwrap();
        if let Some(current) = busy.get(key) {
            return Err(format!("Already busy: {current}."));
        }
        busy.insert(key.to_string(), action.to_string());
        st.cancel.lock().unwrap().remove(key);
    }
    let ctx = Ctx { app: app.clone(), st: st.clone(), key: key.into(), action: action.into(), path_env: String::new() };
    std::thread::spawn(move || {
        let mut ctx = ctx;
        ctx.path_env = ctx.st.path_env();
        let _ = ctx.app.emit(
            "task",
            TaskEvent { key: ctx.key.clone(), action: ctx.action.clone(), state: "running", phase: None, message: None, progress: None, detail: None },
        );
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&ctx)))
            .unwrap_or_else(|_| Err("The launcher hit an internal error.".into()));
        ctx.st.busy.lock().unwrap().remove(&ctx.key);
        if ctx.key == "setup" {
            ctx.st.forget_path();
        }
        let (state, message) = match result {
            Ok(Outcome::Done(m)) => ("done", m),
            Ok(Outcome::Confirm(kind, m)) => (kind, m),
            Err(e) => {
                ctx.log(&format!("✖ {e}"));
                ("error", e)
            }
        };
        let _ = ctx.app.emit(
            "task",
            TaskEvent { key: ctx.key.clone(), action: ctx.action.clone(), state, phase: None, message: Some(message), progress: None, detail: None },
        );
    });
    Ok(())
}

// ─────────────────────────── game steps ───────────────────────────

fn ensure_closed(ctx: &Ctx, g: &GameDef) -> Result<(), String> {
    if procs::game_running(g.process_name, ctx.st.client_path(g).as_deref()) {
        return Err(format!("Close {} first.", g.title));
    }
    Ok(())
}

fn step_install(ctx: &Ctx, g: &GameDef) -> Result<(), String> {
    let dir = ctx.st.checkout(g);
    if git::is_repo(&dir) {
        return Ok(());
    }
    if dir.exists() && std::fs::read_dir(&dir).map(|mut d| d.next().is_some()).unwrap_or(false) {
        return Err(format!("{} already exists and is not a git checkout. Move it away or pick another install folder.", dir.display()));
    }
    std::fs::create_dir_all(dir.parent().unwrap()).map_err(|e| e.to_string())?;
    let branch = ctx.st.branch(g);
    let label = g.branch_def(&branch).map(|b| b.label).unwrap_or(&branch);
    ctx.phase("download", &format!("Downloading {} ({label})", g.title));
    let d = dir.display().to_string();
    // Another branch's checkout already holds most of the history: borrow it so only
    // what's new is downloaded, then copy it in (--dissociate) so each stays independent.
    let sibling = g.folders().into_iter().map(|f| ctx.st.install_root().join(f)).find(|p| *p != dir && git::is_repo(p));
    match sibling {
        Some(s) => {
            let s = s.display().to_string();
            ctx.git(None, &["clone", "--progress", "--reference-if-able", &s, "--dissociate", "--branch", &branch, g.repo, &d])?;
        }
        None => ctx.git(None, &["clone", "--progress", "--branch", &branch, g.repo, &d])?,
    }
    ctx.st.checked.lock().unwrap().insert(g.id.into(), now_ms());
    Ok(())
}

fn step_fetch(ctx: &Ctx, g: &GameDef) -> Result<git::RepoStatus, String> {
    let dir = ctx.st.checkout(g);
    let branch = ctx.st.branch(g);
    ctx.phase("check", "Checking GitLab for updates");
    ctx.git(Some(&dir), &["fetch", "--progress", "--prune", "origin"])?;
    ctx.st.checked.lock().unwrap().insert(g.id.into(), now_ms());
    Ok(git::status(&dir, &branch, &ctx.path_env))
}

/// What an update does with a fetched checkout.
#[derive(Debug, PartialEq)]
enum PullPlan {
    UpToDate,
    FastForward,
    /// GitLab's branch was rewritten (force-pushed or purged). The launcher owns this
    /// checkout and never commits to it, so its "extra" commits are just the old history.
    Reset,
    Blocked(&'static str),
}

fn plan_pull(s: &git::RepoStatus) -> PullPlan {
    if s.dirty {
        return if s.behind == 0 && s.ahead == 0 {
            PullPlan::UpToDate
        } else {
            PullPlan::Blocked("Files in the server folder were changed locally, so the update was skipped. Use Repair to match GitLab.")
        };
    }
    match (s.ahead, s.behind) {
        (0, 0) => PullPlan::UpToDate,
        (0, _) => PullPlan::FastForward,
        _ => PullPlan::Reset,
    }
}

/// Bring the checkout to GitLab's branch. Returns how many commits were pulled.
fn step_pull(ctx: &Ctx, g: &GameDef, strict: bool) -> Result<u32, String> {
    let s = step_fetch(ctx, g)?;
    let dir = ctx.st.checkout(g);
    let branch = ctx.st.branch(g);
    match plan_pull(&s) {
        PullPlan::UpToDate => {
            ctx.log("Already up to date.");
            Ok(0)
        }
        PullPlan::Blocked(msg) => {
            if strict {
                return Err(msg.into());
            }
            ctx.log(&format!("⚠ {msg}"));
            Ok(0)
        }
        PullPlan::FastForward => {
            ensure_closed(ctx, g)?;
            ctx.phase("update", &format!("Installing {} update{}", s.behind, if s.behind == 1 { "" } else { "s" }));
            ctx.git(Some(&dir), &["merge", "--ff-only", &format!("origin/{branch}")])?;
            Ok(s.behind)
        }
        PullPlan::Reset => {
            ensure_closed(ctx, g)?;
            ctx.phase("update", "GitLab's history was rewritten; switching to it");
            if let Some(old) = git::full_head(&dir, &ctx.path_env) {
                ctx.log(&format!("Previous commit {} (still in this folder's git reflog).", old.trim()));
            }
            // Saves, logs and build output are git-ignored, so a hard reset leaves them alone.
            ctx.git(Some(&dir), &["reset", "--hard", &format!("origin/{branch}")])?;
            Ok(s.behind.max(1))
        }
    }
}

fn step_stop(ctx: &Ctx, g: &GameDef) -> Result<(), String> {
    let dir = ctx.st.checkout(g);
    if dir.join(g.stop_script).is_file() {
        let out = ctx.script(g, &dir, g.stop_script, &[])?;
        if out.code != 0 {
            return Err("The stop script reported an error.".into());
        }
    }
    Ok(())
}

fn step_build(ctx: &Ctx, g: &GameDef) -> Result<(), String> {
    ensure_closed(ctx, g)?;
    let dir = ctx.st.checkout(g);
    let branch = ctx.st.branch(g);
    ctx.phase("build", "Building the servers (the first build takes a while)");
    let _ = step_stop(ctx, g);
    let mut args = Vec::new();
    if g.build_takes_zig {
        let zig = prereqs::zig_exe(&ctx.st.tools, &ctx.path_env)
            .ok_or("Zig 0.16.0 is not installed. Open Setup to install it.")?;
        args.push("-Zig".into());
        args.push(zig.display().to_string());
    }
    if g.build_takes_client {
        let client = ctx.st.client_path(g);
        let branch = ctx.st.branch(g);
        if let Some(c) = client.filter(|c| client_ok(g, &branch, Some(c))) {
            args.push("-ClientPath".into());
            args.push(c);
        }
    }
    let started = std::time::Instant::now();
    let out = ctx.script(g, &dir, g.build_script, &args)?;
    if out.code != 0 {
        return Err(last_error(&out.tail, "The build failed. Open the log for details."));
    }
    ctx.st.config.lock().unwrap().game(g.id).build_secs = Some(started.elapsed().as_secs().max(1));
    if let Some(head) = git::full_head(&dir, &ctx.path_env) {
        // Every branch builds into the same folders, so only the latest build is current:
        // switching branches always rebuilds (main's build replaces Audio's, and so on).
        let mut cfg = ctx.st.config.lock().unwrap();
        let built = &mut cfg.game(g.id).built;
        if !g.branch_folders {
            built.clear();
        }
        built.insert(branch, head);
        drop(cfg);
        ctx.st.save()?;
    }
    Ok(())
}

fn last_error(tail: &[String], fallback: &str) -> String {
    tail.iter()
        .rev()
        .map(|l| l.trim())
        .find(|l| {
            !l.is_empty()
                && !l.starts_with("At ")
                && !l.starts_with('+')
                && !l.starts_with("CategoryInfo")
                && !l.starts_with("FullyQualifiedErrorId")
                && !l.chars().all(|c| c == '~' || c == ' ')
        })
        .map(|l| l.to_string())
        .unwrap_or_else(|| fallback.to_string())
}

/// Leftover servers (a crashed session, another checkout, an old mirror) can keep the
/// ports busy and make the play script fail. Stop this checkout's servers the normal
/// way first, then stop any private-server process still on the ports; another
/// program on a port is reported, never killed.
fn step_clear_ports(ctx: &Ctx, g: &GameDef) -> Result<(), String> {
    let _ = step_stop(ctx, g);
    let mut busy = Vec::new();
    for owner in procs::clear_ports(g.ports, &ctx.path_env) {
        match owner {
            procs::PortOwner::Freed { port, name, pid } => ctx.log(&format!("Freed port {port}: stopped {name} (PID {pid})")),
            procs::PortOwner::Busy { port, name, path } => {
                ctx.log(&format!("Port {port} is used by {name} ({path})"));
                busy.push(format!("{port} ({name})"));
            }
        }
    }
    if !busy.is_empty() {
        return Err(format!("These ports are used by other programs: {}. Close them, then press Play again.", busy.join(", ")));
    }
    Ok(())
}

fn step_play(ctx: &Ctx, g: &'static GameDef, switch_revision: bool) -> Result<Outcome, String> {
    ensure_closed(ctx, g)?;
    let dir = ctx.st.checkout(g);
    let client = ctx.st.client_path(g);
    let branch = ctx.st.branch(g);
    let client = client
        .filter(|c| client_ok(g, &branch, Some(c)))
        .ok_or_else(|| format!("Choose your game folder first ({}).", g.client_marker))?;
    if slim::is_slim(Path::new(&client)) {
        // Notices an updated production game. When all is well this takes a second.
        let c = Path::new(&client);
        let version = |c: &Path| ctx.st.game_index(g).and_then(|gi| clients::installed_version(&gi, c));
        let before = version(c);
        slim_tool(ctx, g, c, &[])?;
        if before.is_some() && version(c) != before {
            // Something only the published release has was lost, so the tool went back to that.
            slim_ready(ctx, g, c, None)?;
        }
    }
    ctx.phase("launch", "Clearing the server ports");
    step_clear_ports(ctx, g)?;
    ctx.phase("launch", "Starting the servers and the game");
    let mut args = vec!["-ClientPath".to_string(), client.clone()];
    if g.play_has_switch_revision && (switch_revision || ctx.st.config.lock().unwrap().auto_set_aside) {
        args.push("-SwitchRevision".into());
    }
    let injector = start_injector(ctx, g, &client);
    let out = ctx.script(g, &dir, g.play_script, &args);
    let out = match out {
        Ok(o) if o.code == 0 => o,
        other => {
            // The game won't start, so stop waiting for it.
            if let Some(stop) = &injector {
                stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            other?
        }
    };
    if out.code != 0 {
        let joined = out.tail.join("\n");
        if g.play_has_switch_revision && (joined.contains("Set them aside") || joined.contains("-SwitchRevision")) {
            return Ok(Outcome::Confirm(
                "confirm_set_aside",
                "This game folder has resources downloaded by the official launcher. They need to be set aside (renamed, nothing is deleted) before the private server can use this folder.".into(),
            ));
        }
        if joined.contains("canceled by the user") || joined.contains("cancelled by the user") {
            return Err("The Windows admin prompt was declined, so the game did not start.".into());
        }
        return Err(last_error(&out.tail, "The game failed to start. Open the log for details."));
    }
    watch_game_then_stop(ctx, g);
    Ok(Outcome::Done(format!("{} is running. The servers stop when you close the game.", g.title)))
}

/// Starts a thread that loads the player's extra DLLs into the game once it starts.
/// Returns its stop flag, or None when no DLLs are enabled.
fn start_injector(ctx: &Ctx, g: &'static GameDef, client: &str) -> Option<std::sync::Arc<std::sync::atomic::AtomicBool>> {
    let dlls: Vec<PathBuf> = ctx.st.config.lock().unwrap().games.get(g.id)
        .map(|c| c.inject.iter().filter(|d| d.enabled).map(|d| PathBuf::from(&d.path)).collect())
        .unwrap_or_default();
    if dlls.is_empty() {
        return None;
    }
    let (present, missing): (Vec<PathBuf>, Vec<PathBuf>) = dlls.into_iter().partition(|d| d.is_file());
    for d in &missing {
        ctx.log(&format!("DLL injection: {} no longer exists, so it was skipped.", d.display()));
    }
    if present.is_empty() {
        return None;
    }
    ctx.log(&format!("DLL injection: waiting for the game to load {} DLL{}.", present.len(), if present.len() == 1 { "" } else { "s" }));
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = stop.clone();
    let app = ctx.app.clone();
    let key = ctx.key.clone();
    let client = client.to_string();
    std::thread::spawn(move || {
        let lines = inject::inject_when_started(g.process_name, &client, &present, std::time::Duration::from_secs(180), &|| {
            flag.load(std::sync::atomic::Ordering::Relaxed)
        });
        for line in lines {
            let _ = app.emit("log", LogEvent { key: key.clone(), line });
        }
    });
    Some(stop)
}

/// Safety net: each repo's play script starts its own watcher to stop the servers when
/// the game closes, but if that watcher fails the servers keep running (and keep their
/// files locked against the next build). The launcher watches too: once the game has
/// been seen running and then stays closed, it runs the repo's stop script, which only
/// stops servers that checkout recorded starting.
fn watch_game_then_stop(ctx: &Ctx, g: &'static GameDef) {
    let app = ctx.app.clone();
    let st = ctx.st.clone();
    let path_env = ctx.path_env.clone();
    std::thread::spawn(move || {
        let log = |line: &str| {
            let _ = app.emit("log", LogEvent { key: g.id.to_string(), line: line.to_string() });
        };
        let poll = std::time::Duration::from_secs(3);
        // Wait up to two minutes for the game window to appear.
        let mut seen = false;
        for _ in 0..40 {
            if procs::game_running(g.process_name, st.client_path(g).as_deref()) {
                seen = true;
                break;
            }
            std::thread::sleep(poll);
        }
        if !seen {
            return;
        }
        // Then until it has been closed for two checks in a row (a restart in between,
        // e.g. after an in-game resource update, keeps the servers).
        let mut closed = 0;
        while closed < 2 {
            std::thread::sleep(poll);
            closed = if procs::game_running(g.process_name, st.client_path(g).as_deref()) { 0 } else { closed + 1 };
        }
        // Don't interfere if the launcher started something else for this game meanwhile.
        if st.busy.lock().unwrap().contains_key(g.id) {
            return;
        }
        let dir = st.checkout(g);
        let script = dir.join(g.stop_script);
        #[cfg(target_os = "linux")]
        let script = g.linux_script(g.stop_script).map(|s| dir.join(s)).unwrap_or(script);
        if !script.is_file() {
            return;
        }
        #[cfg(target_os = "linux")]
        let mut cmd = if g.linux_script(g.stop_script).is_some() {
            procs::shell_file(&script, &[], &path_env)
        } else {
            procs::powershell_file(&script, &[], &path_env)
        };
        #[cfg(windows)]
        let mut cmd = procs::powershell_file(&script, &[], &path_env);
        cmd.current_dir(&dir);
        match procs::stream(cmd, |l| log(l)) {
            Ok(out) if out.code == 0 => log("Game closed; servers stopped."),
            Ok(_) | Err(_) => log("⚠ The game closed but the stop script reported a problem. Use Stop servers."),
        }
    });
}

fn run_action(ctx: &Ctx, g: &'static GameDef, action: &str, opts: &StartOpts) -> Result<Outcome, String> {
    let installed = git::is_repo(&ctx.st.checkout(g));
    if !installed && action == "switch" {
        // Nothing downloaded yet: remember the branch so Install clones it.
        let target = opts.branch.clone().filter(|b| g.has_branch(b)).ok_or("Unknown branch.")?;
        ctx.st.config.lock().unwrap().game(g.id).branch = Some(target);
        ctx.st.save()?;
        return Ok(Outcome::Done("Branch selected. It downloads when you install.".into()));
    }
    if !installed && !matches!(action, "install" | "launch" | "client_update" | "client_full") {
        return Err(format!("{} is not installed yet.", g.title));
    }
    match action {
        "install" => {
            step_install(ctx, g)?;
            step_build(ctx, g)?;
            Ok(Outcome::Done(format!("{} is installed and built.", g.title)))
        }
        "check" => {
            ctx.st.refresh_index();
            let s = step_fetch(ctx, g)?;
            Ok(Outcome::Done(match (s.ahead, s.behind) { (0, 0) => "Up to date.".into(), (0, n) => format!("{n} update(s) available."), _ => "GitLab's history was rewritten; Update will switch to it.".into() }))
        }
        "update" => {
            let n = step_pull(ctx, g, true)?;
            let dir = ctx.st.checkout(g);
            let branch = ctx.st.branch(g);
            if !build_current(&ctx.st, g, &dir, &branch, &ctx.path_env) {
                step_build(ctx, g)?;
            }
            Ok(Outcome::Done(if n == 0 { "Already up to date.".into() } else { format!("Updated ({n} new commit(s)) and rebuilt.") }))
        }
        "build" => {
            step_build(ctx, g)?;
            Ok(Outcome::Done("Build finished.".into()))
        }
        "stop" => {
            ctx.phase("stop", "Stopping the servers");
            step_stop(ctx, g)?;
            Ok(Outcome::Done("Servers stopped.".into()))
        }
        "repair" => {
            ensure_closed(ctx, g)?;
            let dir = ctx.st.checkout(g);
            let branch = ctx.st.branch(g);
            step_fetch(ctx, g)?;
            ctx.phase("update", "Resetting server files to match GitLab");
            // Saves, logs and build output are git-ignored, so a hard reset leaves them alone.
            ctx.git(Some(&dir), &["reset", "--hard", &format!("origin/{branch}")])?;
            step_build(ctx, g)?;
            Ok(Outcome::Done("Repaired and rebuilt.".into()))
        }
        "switch" => {
            let target = opts.branch.clone().ok_or("No branch given.")?;
            if !g.has_branch(&target) {
                return Err(format!("{} has no branch {target}.", g.title));
            }
            ensure_closed(ctx, g)?;
            let dir = ctx.st.checkout(g);
            let label = g.branches.iter().find(|b| b.name == target).map(|b| b.label).unwrap_or("");
            if !g.branch_folders && git::status(&dir, &target, &ctx.path_env).dirty {
                return Err("Files in the server folder were changed locally. Use Repair first.".into());
            }
            if g.branch_folders {
                // Each branch has its own folder: just show the other one. Nothing is
                // checked out or rebuilt, and the other branch's servers stay as they are.
                ctx.st.config.lock().unwrap().game(g.id).branch = Some(target.clone());
                ctx.st.save()?;
                let ready = git::is_repo(&ctx.st.checkout(g));
                return Ok(Outcome::Done(if ready { format!("Switched to {label}.") } else { format!("Switched to {label}. Install downloads it into its own folder.") }));
            }
            ctx.phase("check", &format!("Switching to the {label} branch"));
            let _ = step_stop(ctx, g);
            ctx.git(Some(&dir), &["fetch", "--progress", "origin", &target])?;
            // Track origin/<branch> whether or not a local branch exists yet.
            ctx.git(Some(&dir), &["checkout", "-B", &target, &format!("origin/{target}")])?;
            {
                ctx.st.config.lock().unwrap().game(g.id).branch = Some(target.clone());
            }
            ctx.st.save()?;
            if !build_current(&ctx.st, g, &dir, &target, &ctx.path_env) {
                step_build(ctx, g)?;
            }
            Ok(Outcome::Done(format!("Switched to {label}.")))
        }
        "tc_apply" | "tc_restore" => {
            // The servers read and write the save, so the game and every server from
            // this checkout must be closed before the file is swapped.
            ensure_closed(ctx, g)?;
            let dir = ctx.st.checkout(g);
            if !dir.join(g.save_file).exists() && action == "tc_apply" {
                return Err("There's no save yet. Launch the game and log in once, then close it and try again.".into());
            }
            ctx.phase("stop", "Stopping the servers");
            let _ = step_stop(ctx, g);
            let still = procs::running_under(&dir, &ctx.path_env);
            if !still.is_empty() {
                return Err(format!("Close these first: {}. The save wasn't changed.", still.join(", ")));
            }
            if action == "tc_apply" {
                ctx.phase("save", "Swapping in the TC standard save");
                match tcsave::apply(g, g.tc_for(&ctx.st.branch(g)), &dir)? {
                    tcsave::Applied::Kept(kept) => {
                        ctx.log(&format!("Your save was kept as {kept}"));
                        Ok(Outcome::Done(format!("TC standard save in use. Your save was kept as {kept}.")))
                    }
                    tcsave::Applied::Upgraded => {
                        ctx.log("Replaced the older TC standard save with the current one.");
                        Ok(Outcome::Done("The TC standard save is up to date. Swap back still returns to your own save.".into()))
                    }
                }
            } else {
                ctx.phase("save", "Swapping your original save back");
                let kept = tcsave::restore(g, &dir)?;
                ctx.log(&format!("The TC save was kept as {kept}"));
                Ok(Outcome::Done("Your original save is back.".into()))
            }
        }
        "client_update" => step_client_update(ctx, g),
        "client_full" => step_client_full(ctx, g, opts.dest.as_deref()),
        "client_slim" => step_client_slim(ctx, g, opts.dest.as_deref()),
        "client_slim_repair" => step_slim_repair(ctx, g),
        "client_remove_full" => step_remove_full(ctx, g),
        "launch" => {
            step_install(ctx, g)?;
            let auto = ctx.st.config.lock().unwrap().auto_update;
            if auto {
                if let Err(e) = step_pull(ctx, g, false) {
                    // Offline or GitLab unreachable: play what is installed.
                    ctx.log(&format!("⚠ Could not check for updates: {e}"));
                }
            }
            let dir = ctx.st.checkout(g);
            let branch = ctx.st.branch(g);
            if !build_current(&ctx.st, g, &dir, &branch, &ctx.path_env) {
                step_build(ctx, g)?;
            }
            step_play(ctx, g, opts.switch_revision)
        }
        other => Err(format!("Unknown action {other}.")),
    }
}

// ───────────────────────── game client ─────────────────────────

fn transfer_detail(done: u64, total: u64, speed: f64) -> String {
    let mut d = format!("{:.2} / {}", done as f64 / 1024f64.powi(3), clients::gib(total));
    if speed > 0.0 {
        d.push_str(&format!(" · {:.1} MB/s", speed / 1e6));
    }
    d
}

/// Before touching the game folder: the game closed and this game's servers stopped.
fn client_closed(ctx: &Ctx, g: &GameDef) -> Result<(), String> {
    ensure_closed(ctx, g)?;
    if git::is_repo(&ctx.st.checkout(g)) {
        ctx.phase("stop", "Stopping the servers");
        let _ = step_stop(ctx, g);
    }
    Ok(())
}

/// One patch to fetch: where it goes, and the link that answered.
struct PatchJob<'a> {
    patch: &'a clients::Patch,
    file: PathBuf,
    url: String,
    size: u64,
}

fn plan_patches<'a>(ctx: &Ctx, steps: Vec<&'a clients::Patch>, downloads: &Path, full_hint: &str) -> Result<Vec<PatchJob<'a>>, String> {
    // Check every link in the chain before downloading anything, so a dead link further
    // along is reported now rather than after gigabytes of earlier updates.
    ctx.phase("check", "Checking the download links");
    let mut plan = Vec::new();
    for p in steps {
        let file = clients::patch_file(downloads, p);
        if !p.approx && clients::is_complete(&file, p.size) {
            plan.push(PatchJob { patch: p, file, url: p.url.clone(), size: p.size });
            continue;
        }
        match clients::first_working(p.urls(), p.size, p.approx) {
            Ok((url, size)) => {
                if url != p.url {
                    ctx.log(&format!("Using a mirror for {} → {}: {url}", p.from, p.to));
                }
                plan.push(PatchJob { patch: p, file, url: url.to_string(), size });
            }
            Err(why) => {
                ctx.log(&format!("⚠ {} → {} link down: {why}", p.from, p.to));
                return Err(clients::link_down_message(&format!("the {} → {} update", p.from, p.to), &why, full_hint));
            }
        }
    }
    Ok(plan)
}

/// Download one patch (resumable) and check it. Does nothing if it's already there.
fn download_patch(ctx: &Ctx, aria2: &Path, downloads: &Path, job: &PatchJob, tag: &str, full_hint: &str) -> Result<(), String> {
    let PatchJob { patch: p, file, url, size } = job;
    let size = *size;
    let partial = clients::partial_bytes(file);
    let already = clients::is_complete(file, size);
    if !already {
        if let Some(free) = clients::free_bytes(downloads) {
            // The rest of the download plus room for Zift's working files.
            let need = size.saturating_sub(partial) + (2 << 30);
            if free < need {
                return Err(format!(
                    "Not enough disk space on {}: the update needs about {}, {} is free.",
                    downloads.display(),
                    clients::gib(need),
                    clients::gib(free)
                ));
            }
        }
    }
    let msg = format!("Downloading the {} → {} update{tag}", p.from, p.to);
    ctx.phase("client-download", &msg);
    ctx.log(&format!("{url} → {}", file.display()));
    clients::download_aria2(aria2, &ctx.path_env, url, file, size, &mut clients::Transfer {
        cancelled: &|| ctx.cancelled(),
        progress: &mut |d, t, s| ctx.progress("client-download", &msg, d as f64 * 100.0 / t as f64, transfer_detail(d, t, s)),
        log: &|l| ctx.log(l),
    })
    .map_err(|e| {
        // A link can go down mid-download; say so instead of "try again".
        if e == clients::CANCELLED {
            return e;
        }
        match clients::probe(url) {
            clients::Link::Down(why) => clients::link_down_message(
                &format!("the {} → {} update", p.from, p.to),
                &format!("{}: {why}", url.split('/').nth(2).unwrap_or(url)),
                &format!(" (the part already downloaded is kept){full_hint}"),
            ),
            clients::Link::Up(_) => e,
        }
    })?;
    if let Some(sum) = &p.sha256 {
        let m = format!("Checking the download{tag}");
        ctx.phase("client-verify", &m);
        clients::verify_sha256(file, sum, &mut clients::Transfer {
            cancelled: &|| ctx.cancelled(),
            progress: &mut |d, t, _| ctx.progress("client-verify", &m, d as f64 * 100.0 / t as f64, String::new()),
            log: &|l| ctx.log(l),
        })?;
    }
    Ok(())
}

/// Task key of a game's preload. It's separate from the game's own key, so the player can
/// keep playing while the next version downloads.
fn preload_key(g: &GameDef) -> String {
    format!("{}:preload", g.id)
}

/// Download the next client version's patches without applying them: until the server moves,
/// it only accepts the current version. `client_update` finds the files and applies them.
fn step_client_preload(ctx: &Ctx, g: &GameDef) -> Result<Outcome, String> {
    ctx.phase("check", "Checking the next client version");
    ctx.st.refresh_index();
    let gi = ctx.st.game_index(g).ok_or("There are no client updates listed for this game.")?;
    let branch = ctx.st.branch(g);
    let client = ctx.st.client_path(g).filter(|c| client_ok(g, &branch, Some(c))).ok_or("Choose your game folder first.")?;
    let client = PathBuf::from(client);
    let have = clients::installed_version(&gi, &client)
        .ok_or_else(|| format!("Couldn't read the client version ({} is missing).", gi.version_file))?;
    let (next, steps) = clients::preload_steps(&gi, &have).ok_or("There's nothing to preload for this client right now.")?;
    let downloads = clients::downloads_dir(&client);
    std::fs::create_dir_all(&downloads).map_err(|e| format!("Can't create {}: {e}", downloads.display()))?;
    let aria2 = clients::aria2_exe(&ctx.st.tools)?;
    let plan = plan_patches(ctx, steps, &downloads, "")?;
    let n = plan.len();
    for (i, job) in plan.iter().enumerate() {
        let tag = if n > 1 { format!(" ({}/{n})", i + 1) } else { String::new() };
        download_patch(ctx, &aria2, &downloads, job, &tag, "")?;
    }
    Ok(Outcome::Done(format!("{next} is preloaded. Keep playing on {have}; the launcher installs {next} when the server moves to it.")))
}

/// Download each ziff from the installed version up to the one the server needs and
/// apply it with Zift.
fn step_client_update(ctx: &Ctx, g: &GameDef) -> Result<Outcome, String> {
    ctx.phase("check", "Checking the game client");
    ctx.st.refresh_index();
    let gi = ctx.st.game_index(g).ok_or("There are no client updates listed for this game.")?;
    let branch = ctx.st.branch(g);
    let client = ctx.st.client_path(g).filter(|c| client_ok(g, &branch, Some(c))).ok_or("Choose your game folder first.")?;
    let client = PathBuf::from(client);
    if slim::is_slim(&client) {
        // Never patch these with Zift: it would read the placeholder files as zeros.
        client_closed(ctx, g)?;
        slim_ready(ctx, g, &client, None)?;
        return Ok(Outcome::Done(format!("Slim client updated to {}.", clients::installed_version(&gi, &client).unwrap_or_default())));
    }
    let have = clients::installed_version(&gi, &client)
        .ok_or_else(|| format!("Couldn't read the client version ({} is missing).", gi.version_file))?;
    let steps = clients::chain(&gi, &have, &gi.current)
        .ok_or_else(|| format!("There's no patch from {have} to {}. Download the full client instead.", gi.current))?;
    if steps.is_empty() {
        return Ok(Outcome::Done(format!("The game client is already {}.", gi.current)));
    }
    client_closed(ctx, g)?;
    let downloads = clients::downloads_dir(&client);
    std::fs::create_dir_all(&downloads).map_err(|e| format!("Can't create {}: {e}", downloads.display()))?;
    let zift = clients::zift_exe(&ctx.st.tools)?;
    let aria2 = clients::aria2_exe(&ctx.st.tools)?;
    let full_hint = format!(", or use Install new client to download the full {} client", gi.current);
    let plan = plan_patches(ctx, steps, &downloads, &full_hint)?;
    let n = plan.len();
    for (i, job) in plan.into_iter().enumerate() {
        let tag = if n > 1 { format!(" ({}/{n})", i + 1) } else { String::new() };
        download_patch(ctx, &aria2, &downloads, &job, &tag, &full_hint)?;
        let PatchJob { patch: p, file, .. } = job;
        // The game may have been started while the download ran.
        client_closed(ctx, g)?;
        ctx.phase("client-prepare", "Making game files writable");
        let fixed = clients::clear_read_only(&client)?;
        ctx.log(&if fixed == 0 { "No read-only files.".to_string() } else { format!("Cleared read-only on {fixed} file(s).") });
        // A .zift-work folder left by an earlier, finished apply makes Zift refuse new
        // patches; only one left by an interrupted apply of this same patch is kept,
        // so that apply can resume.
        let marker = clients::apply_marker(&file);
        if !marker.exists() && clients::remove_zift_work(&client)? {
            ctx.log("Removed a leftover .zift-work folder from an earlier update.");
        }
        std::fs::write(&marker, b"").map_err(|e| format!("Can't write {}: {e}", marker.display()))?;
        let msg = format!("Applying the {} → {} update{tag}", p.from, p.to);
        ctx.phase("client-apply", &msg);
        ctx.log(&format!("$ zift {} {} -a -y", file.display(), client.display()));
        // Zift draws its progress bars only when attached to a console, so it runs in a
        // hidden pseudo-console and the launcher reads the screen.
        let args = [file.as_os_str(), client.as_os_str(), std::ffi::OsStr::new("-a"), std::ffi::OsStr::new("-y")];
        let mut logged = 0usize;
        let mut best = 0.0f64;
        let mut on_screen = |lines: &[String]| {
            // The bar line for the current stage is the last one starting with its label.
            if let Some((stage, pct)) = lines.iter().rev().find_map(|l| clients::zift_percent(l.trim_start())) {
                let overall = if stage == "check" { pct * 0.1 } else { 10.0 + pct * 0.9 };
                if overall > best {
                    best = overall;
                    ctx.progress("client-apply", &msg, overall, String::new());
                }
            }
            // Log finished lines as they appear (the bottom line may still be redrawing).
            let done = lines.len().saturating_sub(1);
            for l in lines.iter().take(done).skip(logged) {
                if clients::zift_percent(l.trim_start()).is_none() {
                    ctx.log(l);
                }
            }
            logged = logged.max(done);
        };
        let (code, screen) = match conpty::run(&zift, &args, &client, &mut on_screen) {
            Ok(r) => r,
            Err(e) => {
                // Without ConPTY, run Zift plainly and report only its final result.
                ctx.log(&format!("⚠ {e}; applying without live progress"));
                let mut cmd = procs::command(&zift.display().to_string(), &ctx.path_env);
                cmd.args(args).current_dir(&client);
                #[cfg(target_os = "linux")]
                if let Some(prefix) = procs::wine_prefix(&client) {
                    cmd.env("WINEPREFIX", prefix);
                }
                let out = procs::stream(cmd, |l| ctx.log(l))?;
                (out.code, out.tail)
            }
        };
        if let Some(last_line) = screen.last().filter(|_| logged < screen.len()) {
            ctx.log(last_line);
        }
        match clients::zift_result(code, &screen) {
            clients::ZiftResult::Applied => {}
            clients::ZiftResult::NoCrashReporter => {
                ctx.log("Unity's crash reporter isn't in the game folder. The game doesn't need it; everything else was updated.");
            }
            clients::ZiftResult::Failed(why) => {
                let why = why.unwrap_or_else(|| last_error(&screen, "Zift reported an error"));
                return Err(format!("The update didn't apply: {why}. The download is kept; trying again resumes where it stopped."));
            }
        }
        let now = clients::installed_version(&gi, &client).unwrap_or_default();
        if now != p.to {
            return Err(format!("The update finished but the client reports {now} instead of {}. Check the log.", p.to));
        }
        let _ = std::fs::remove_file(&file);
        // Zift's working folder must not stay behind: it blocks the next update.
        clients::remove_zift_work(&client)?;
        let _ = std::fs::remove_file(&marker);
        ctx.log(&format!("Client is now {now}; removed {} and .zift-work", file.display()));
    }
    let _ = std::fs::remove_dir(&downloads); // only removes it if empty
    Ok(Outcome::Done(format!("Game client updated to {}.", gi.current)))
}

/// Download the full client archive into `dest`, extract it, and use it as the game folder.
fn step_client_full(ctx: &Ctx, g: &GameDef, dest: Option<&str>) -> Result<Outcome, String> {
    ctx.phase("check", "Checking the client index");
    ctx.st.refresh_index();
    let gi = ctx.st.game_index(g).ok_or("There's no full client listed for this game.")?;
    let full = gi.full.clone().ok_or("There's no full client listed for this game.")?;
    let dest = PathBuf::from(dest.ok_or("Choose where to put the game first.")?);
    std::fs::create_dir_all(&dest).map_err(|e| format!("Can't use {}: {e}", dest.display()))?;
    let name = full.url.rsplit('/').next().filter(|s| !s.is_empty()).unwrap_or("client.zip").to_string();
    let zip = dest.join(&name);
    let partial = clients::partial_bytes(&zip);
    let downloaded = clients::is_complete(&zip, full.size);
    if !downloaded {
        let what = format!("the full {} client", full.version);
        if let Err(why) = clients::first_working([full.url.as_str()], full.size, false) {
            ctx.log(&format!("⚠ full client link down: {why}"));
            return Err(clients::link_down_message(&what, &why, ""));
        }
        if let Some(free) = clients::free_bytes(&dest) {
            // The archive and its extracted copy both exist until the archive is removed.
            let need = full.size.saturating_sub(partial) + full.size + (2 << 30);
            if free < need {
                return Err(format!(
                    "Not enough disk space on {}: needs about {} to download and extract, {} is free.",
                    dest.display(),
                    clients::gib(need),
                    clients::gib(free)
                ));
            }
        }
        let msg = format!("Downloading the {} client", full.version);
        ctx.phase("client-download", &msg);
        ctx.log(&format!("{} → {}", full.url, zip.display()));
        let aria2 = clients::aria2_exe(&ctx.st.tools)?;
        clients::download_aria2(&aria2, &ctx.path_env, &full.url, &zip, full.size, &mut clients::Transfer {
            cancelled: &|| ctx.cancelled(),
            progress: &mut |d, t, s| ctx.progress("client-download", &msg, d as f64 * 100.0 / t as f64, transfer_detail(d, t, s)),
            log: &|l| ctx.log(l),
        })
        .map_err(|e| match (e == clients::CANCELLED, clients::probe(&full.url)) {
            (false, clients::Link::Down(why)) => clients::link_down_message(
                &what,
                &format!("{}: {why}", full.url.split('/').nth(2).unwrap_or(&full.url)),
                " (the part already downloaded is kept)",
            ),
            _ => e,
        })?;
    }
    if let Some(sum) = &full.sha256 {
        ctx.phase("client-verify", "Checking the download");
        clients::verify_sha256(&zip, sum, &mut clients::Transfer {
            cancelled: &|| ctx.cancelled(),
            progress: &mut |d, t, _| ctx.progress("client-verify", "Checking the download", d as f64 * 100.0 / t as f64, String::new()),
            log: &|l| ctx.log(l),
        })?;
    }
    let msg = "Extracting the game client";
    ctx.phase("client-extract", msg);
    let game = clients::extract(&zip, &dest, &full.folder, &mut clients::Transfer {
        cancelled: &|| ctx.cancelled(),
        progress: &mut |d, t, _| ctx.progress("client-extract", msg, d as f64 * 100.0 / t as f64, transfer_detail(d, t, 0.0)),
        log: &|l| ctx.log(l),
    })?;
    if !game.join(g.client_marker).is_file() {
        return Err(format!("Extracted, but {} wasn't found in {}. The archive is kept.", g.client_marker, game.display()));
    }
    let _ = std::fs::remove_file(&zip);
    ctx.log(&format!("Removed {}", zip.display()));
    ctx.st.set_client_path(g, game.display().to_string());
    ctx.st.save()?;
    Ok(Outcome::Done(format!("Game client {} is ready in {}.", full.version, game.display())))
}

// ─────────────────────── slim client (beta) ───────────────────────

/// The production folder a slim client may read from, once the setting is on.
fn slim_production(st: &AppState, g: &GameDef) -> Result<PathBuf, String> {
    let saved = st.slim_saved(g);
    if !saved.enabled {
        return Err("This is a slim client. Turn on Slim game client in Settings to use it, or choose your full client.".into());
    }
    let production = saved.production.ok_or("Choose your production game folder in Settings under Slim game client first.")?;
    slim::find_production(Path::new(&production))
        .map_err(|_| format!("Your production game wasn't found in {production}. Choose its folder again under Settings → Slim game client."))
}

/// Brings `client` to the version this server needs, showing the tool's progress.
fn slim_tool(ctx: &Ctx, g: &GameDef, client: &Path, extra: &[std::ffi::OsString]) -> Result<serde_json::Value, String> {
    let production = slim_production(&ctx.st, g)?;
    ctx.phase("client-slim-check", "Checking the slim client");
    ctx.log(&format!("{} reads from {}", client.display(), production.display()));
    let mut current = "client-slim-check";
    slim::run(&ctx.st.checkout(g), client, &production, extra, &ctx.path_env, &|| ctx.cancelled(), &mut |line, step| {
        let Some(s) = step else { return ctx.log(line) };
        if s.phase != current {
            current = s.phase;
            ctx.phase(s.phase, s.message);
        }
        if let Some(p) = s.percent {
            ctx.progress(s.phase, s.message, p, s.detail);
        }
    })
}

/// Gets a slim client ready and then up to the version the server needs, with the same patches
/// a full client uses. `first` are the arguments for getting it ready; None when that's done.
fn slim_ready(ctx: &Ctx, g: &GameDef, client: &Path, first: Option<&[std::ffi::OsString]>) -> Result<serde_json::Value, String> {
    ctx.st.refresh_index();
    let gi = ctx.st.game_index(g).ok_or("There are no client updates listed for this game.")?;
    let steps = |c: &Path| clients::installed_version(&gi, c).and_then(|v| clients::chain(&gi, &v, &gi.current)).unwrap_or_default();
    let (mut changed, mut damaged, mut downloaded, mut patches) = (0, 0, 0, 0);
    // Without patches first: a client that isn't there or isn't complete has nothing to patch.
    let mut done = serde_json::Value::Null;
    if let Some(extra) = first {
        done = slim_tool(ctx, g, client, extra)?;
        changed += done["changed_files"].as_u64().unwrap_or(0);
        damaged += done["damaged_files"].as_u64().unwrap_or(0);
        downloaded += done["downloaded"].as_u64().unwrap_or(0);
    }
    // More than once only when the tool had to go back to the published release.
    for _ in 0..3 {
        let todo = steps(client);
        if todo.is_empty() {
            break;
        }
        let branch = ctx.st.branch(g);
        let checkout = ctx.st.checkout(g);
        if !build_current(&ctx.st, g, &checkout, &branch, &ctx.path_env) {
            step_build(ctx, g)?; // the tool reads patches with a small library from there
        }
        let downloads = clients::downloads_dir(client);
        std::fs::create_dir_all(&downloads).map_err(|e| format!("Can't create {}: {e}", downloads.display()))?;
        let aria2 = clients::aria2_exe(&ctx.st.tools)?;
        let plan = plan_patches(ctx, todo, &downloads, "")?;
        for (i, job) in plan.iter().enumerate() {
            let tag = if plan.len() > 1 { format!(" ({}/{})", i + 1, plan.len()) } else { String::new() };
            let had = clients::is_complete(&job.file, job.size);
            download_patch(ctx, &aria2, &downloads, job, &tag, "")?;
            downloaded += if had { 0 } else { job.size };
        }
        // The game may have been started while the download ran.
        client_closed(ctx, g)?;
        let args: Vec<std::ffi::OsString> = plan.iter().flat_map(|j| ["--patch".into(), j.file.clone().into()]).collect();
        done = slim_tool(ctx, g, client, &args)?;
        changed += done["changed_files"].as_u64().unwrap_or(0);
        downloaded += done["downloaded"].as_u64().unwrap_or(0);
        patches += plan.len();
        if steps(client).is_empty() {
            for job in &plan {
                let _ = std::fs::remove_file(&job.file);
            }
            let _ = std::fs::remove_dir(&downloads); // only removes it if empty
        }
    }
    if !steps(client).is_empty() {
        return Err(format!("The slim client couldn't be brought to {}. The downloads are kept; check the log, then try again.", gi.current));
    }
    Ok(serde_json::json!({ "changed_files": changed, "damaged_files": damaged, "downloaded": downloaded, "patches": patches, "client": done["client"] }))
}

/// Makes a slim copy of the chosen client in a new folder and switches to it. The old
/// folder is only read. Without a client yet, everything production lacks is downloaded.
fn step_client_slim(ctx: &Ctx, g: &GameDef, dest: Option<&str>) -> Result<Outcome, String> {
    if !ctx.st.slim_saved(g).enabled {
        return Err("Turn on Slim game client in Settings first.".into());
    }
    let production = slim_production(&ctx.st, g)?;
    let branch = ctx.st.branch(g);
    let current = ctx.st.client_path(g).filter(|c| client_ok(g, &branch, Some(c))).map(PathBuf::from);
    if current.as_deref().is_some_and(slim::is_slim) {
        return Err("Your game client is already slim.".into());
    }
    let dest = PathBuf::from(dest.ok_or("Choose where to put the slim client first.")?);
    if current.iter().chain([&production, &ctx.st.checkout(g)]).any(|p| slim::overlaps(p, &dest)) {
        return Err("Put the slim client in a folder of its own, outside your game folders and the server folder.".into());
    }
    client_closed(ctx, g)?;
    let seed: Vec<std::ffi::OsString> = current.iter().flat_map(|c| ["--seed".into(), c.into()]).collect();
    let done = slim_ready(ctx, g, &dest, Some(&seed))?;
    if let Some(why) = client_problem(g, &branch, dest.to_str()) {
        return Err(format!("The slim client was made, but {why}"));
    }
    if let Some(c) = &current {
        let n = slim::carry_settings(c, &dest)?;
        ctx.log(&format!("Copied {n} settings file(s) from {}", c.display()));
        ctx.st.config.lock().unwrap().game(g.id).full_client = Some(c.display().to_string());
    }
    ctx.st.set_client_path(g, dest.display().to_string());
    ctx.st.save()?;
    let downloaded = clients::gib(done["downloaded"].as_u64().unwrap_or(0));
    Ok(Outcome::Done(match &current {
        Some(c) => format!("Your slim client is ready in {} ({downloaded} downloaded). {} is unchanged; try the slim client before you delete it.", dest.display(), c.display()),
        None => format!("Your slim client is ready in {} ({downloaded} downloaded).", dest.display()),
    }))
}

/// Reads everything again and replaces what's damaged.
fn step_slim_repair(ctx: &Ctx, g: &GameDef) -> Result<Outcome, String> {
    let client = ctx.st.client_path(g).map(PathBuf::from).filter(|c| slim::is_slim(c)).ok_or("The chosen game folder isn't a slim client.")?;
    client_closed(ctx, g)?;
    let done = slim_ready(ctx, g, &client, Some(&["--verify".into()]))?;
    // Not changed_files: a full check lists every file it reads from production there.
    let n = done["damaged_files"].as_u64().unwrap_or(0);
    Ok(Outcome::Done(if n == 0 { "The slim client is complete and undamaged.".into() } else { format!("The slim client is repaired ({n} file{}).", if n == 1 { "" } else { "s" }) }))
}

/// Deletes the full client that slimming left behind. Only after the slim one proves to be
/// complete, and only the game's own files.
fn step_remove_full(ctx: &Ctx, g: &GameDef) -> Result<Outcome, String> {
    let production = slim_production(&ctx.st, g)?;
    let client = ctx.st.client_path(g).map(PathBuf::from).filter(|c| slim::is_slim(c)).ok_or("Use the slim client first, then delete the full one.")?;
    let full = ctx.st.slim_saved(g).full_client.map(PathBuf::from).ok_or("There's no full client left to delete.")?;
    if slim::is_slim(&full) || !full.join(g.client_marker).is_file() || [&client, &production, &ctx.st.checkout(g)].iter().any(|p| slim::overlaps(p, &full)) {
        return Err(format!("{} isn't a separate full client, so nothing was deleted.", full.display()));
    }
    if procs::game_running(g.process_name, full.to_str()) {
        return Err(format!("Close {} first.", g.title));
    }
    client_closed(ctx, g)?;
    slim_tool(ctx, g, &client, &[])?;
    let msg = "Deleting the full client";
    ctx.phase("client-remove", msg);
    ctx.log(&format!("Deleting the game files in {}", full.display()));
    let done = slim::remove_full(&full, &|| ctx.cancelled(), &mut |n, of, b| {
        if n % 50 == 0 || n == of {
            ctx.progress("client-remove", msg, n as f64 * 100.0 / of as f64, format!("{n} / {of} files · {} freed", clients::gib(b)));
        }
    })?;
    ctx.st.config.lock().unwrap().game(g.id).full_client = None;
    ctx.st.save()?;
    let rest = if done.kept { format!(" Files that aren't part of the game, such as combat logs, are still in {}.", full.display()) } else { String::new() };
    Ok(Outcome::Done(format!("Deleted the full client and freed {}.{rest}", clients::gib(done.bytes))))
}

// ─────────────────────────── commands ───────────────────────────

#[derive(Deserialize, Default)]
struct StartOpts {
    #[serde(default)]
    switch_revision: bool,
    branch: Option<String>,
    /// Folder to put a full client download in.
    dest: Option<String>,
}

#[tauri::command]
async fn overview(st: State<'_, Shared>) -> Result<serde_json::Value, String> {
    let st = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let path_env = st.path_env();
        let games: Vec<GameStatus> = games::GAMES.iter().map(|g| status_of(&st, g, &path_env)).collect();
        let cfg = st.config.lock().unwrap().clone();
        let settings = Settings {
            platform: if cfg!(target_os = "linux") { "linux" } else { "windows" },
            install_root: st.install_root().display().to_string(),
            default_root: st.default_root.display().to_string(),
            auto_update: cfg.auto_update,
            auto_set_aside: cfg.auto_set_aside,
            compress_logs: cfg.compress_logs,
            // Existing installs count as chosen, so upgrades skip the first-startup step.
            // Any branch's copy counts, not only the selected one (a branch that isn't
            // downloaded yet must not bring back the first-startup screen).
            root_chosen: cfg.root_chosen || games.iter().any(|g| g.repo_status.installed) || {
                let root = st.install_root();
                games::GAMES.iter().any(|g| g.folders().iter().any(|f| git::is_repo(&root.join(f))))
            },
            version: env!("CARGO_PKG_VERSION").into(),
        };
        serde_json::json!({ "games": games, "settings": settings, "setupBusy": st.busy.lock().unwrap().get("setup").cloned() })
    })
    .await
    .map_err(|e| e.to_string())
}

const CLIENT_UPDATE_LABEL: &str = "Updating the game client";

#[tauri::command]
fn start(app: AppHandle, game: String, action: String, opts: Option<StartOpts>) -> Result<(), String> {
    let g = games::find(&game)?;
    let opts = opts.unwrap_or_default();
    let label = match action.as_str() {
        "install" => "Installing",
        "check" => "Checking for updates",
        "update" => "Updating",
        "build" => "Building",
        "stop" => "Stopping servers",
        "repair" => "Repairing",
        "switch" => "Switching branch",
        "launch" => "Launching",
        "tc_apply" => "Swapping in the TC save",
        "tc_restore" => "Restoring your save",
        "client_update" => CLIENT_UPDATE_LABEL,
        "client_full" => "Downloading the full game client",
        "client_slim" => "Making the slim client",
        "client_slim_repair" => "Checking the slim client",
        "client_remove_full" => "Deleting the full client",
        _ => "Working",
    };
    let a = action.clone();
    // The preload and the update write the same files, so they never run together.
    {
        let st = app.state::<Shared>();
        let busy = st.busy.lock().unwrap();
        if action == "client_update" && busy.contains_key(&preload_key(g)) {
            return Err("The next version is still downloading. Let it finish, or cancel it first.".into());
        }
        if action == "client_preload" && busy.get(g.id).is_some_and(|b| b == CLIENT_UPDATE_LABEL) {
            return Err("The game client is being updated. Preload once that's done.".into());
        }
    }
    if action == "client_preload" {
        return spawn_task(app, &preload_key(g), "Preloading the next game client", move |ctx| step_client_preload(ctx, g));
    }
    spawn_task(app, g.id, label, move |ctx| run_action(ctx, g, &a, &opts))
}

#[tauri::command]
fn cancel_task(st: State<'_, Shared>, key: String) {
    st.cancel.lock().unwrap().insert(key);
}

#[tauri::command]
fn set_client(st: State<'_, Shared>, game: String, path: String) -> Result<(), String> {
    let g = games::find(&game)?;
    let p = PathBuf::from(path.trim().trim_matches('"'));
    let branch = st.branch(g);
    if let Some(why) = client_problem(g, &branch, p.to_str()) {
        let v = st.game_index(g).map(|i| i.current).unwrap_or_default();
        let hint = g.branch_def(&branch).map(|b| b.client_hint).filter(|s| !s.is_empty()).unwrap_or(g.client_hint);
        return Err(if why.starts_with("That's the") { why } else { format!("{why} {}.", hint.replace("{version}", &v)) });
    }
    if slim::is_slim(&p) {
        slim_production(&st, g)?;
    }
    st.set_client_path(g, p.display().to_string());
    st.save()
}

/// The production game a slim client reads from. It's only ever read.
#[tauri::command]
fn set_production(st: State<'_, Shared>, game: String, path: String) -> Result<(), String> {
    let g = games::find(&game)?;
    let found = slim::find_production(Path::new(path.trim().trim_matches('"')))?;
    if st.client_path(g).is_some_and(|c| slim::overlaps(Path::new(&c), &found)) {
        return Err("That's the folder this server's game client is in. Choose your normal Zenless Zone Zero install.".into());
    }
    st.config.lock().unwrap().game(g.id).production_path = Some(found.display().to_string());
    st.save()
}

/// Turns the slim client setting on or off. Neither changes any game folder.
#[tauri::command]
fn set_slim(st: State<'_, Shared>, game: String, on: bool) -> Result<(), String> {
    let g = games::find(&game)?;
    slim_switch(&st, g, on)?;
    st.save()
}

fn slim_switch(st: &AppState, g: &GameDef, on: bool) -> Result<(), String> {
    if !g.slim {
        return Err(format!("{} has no slim client.", g.title));
    }
    if on {
        let production = st.slim_saved(g).production.ok_or("Choose your production game folder first.")?;
        slim::find_production(Path::new(&production))?;
    } else if st.client_path(g).is_some_and(|c| slim::is_slim(Path::new(&c))) {
        return Err("Your game folder is a slim client, which needs this setting. Choose your full client first.".into());
    }
    st.config.lock().unwrap().game(g.id).slim = on;
    Ok(())
}

/// Saves the list of DLLs to load into a game. Newly added ones are checked first.
#[tauri::command]
fn set_inject(st: State<'_, Shared>, game: String, dlls: Vec<inject::InjectDll>) -> Result<(), String> {
    let g = games::find(&game)?;
    let mut seen = std::collections::HashSet::new();
    let mut clean = Vec::new();
    for d in dlls {
        let path = d.path.trim().trim_matches('"').to_string();
        if !seen.insert(path.to_lowercase()) {
            continue;
        }
        if d.enabled {
            inject::check_dll(Path::new(&path))?;
        }
        clean.push(inject::InjectDll { path, enabled: d.enabled });
    }
    st.config.lock().unwrap().game(g.id).inject = clean;
    st.save()
}

#[tauri::command]
fn save_settings(st: State<'_, Shared>, auto_update: bool, auto_set_aside: bool, compress_logs: bool) -> Result<(), String> {
    {
        let mut cfg = st.config.lock().unwrap();
        cfg.auto_update = auto_update;
        cfg.auto_set_aside = auto_set_aside;
        cfg.compress_logs = compress_logs;
    }
    st.save()
}

/// First startup: set where the servers will be cloned. Only while nothing is installed;
/// after that the folder is changed with Move.
#[tauri::command]
fn choose_install_root(st: State<'_, Shared>, path: Option<String>) -> Result<(), String> {
    let root = path.map(PathBuf::from).unwrap_or_else(|| st.default_root.clone());
    let root_now = st.install_root();
    if games::GAMES.iter().any(|g| g.folders().iter().any(|f| git::is_repo(&root_now.join(f)))) {
        return Err("Servers are already installed. Use Move in Settings to change the folder.".into());
    }
    std::fs::create_dir_all(&root).map_err(|e| format!("Can't use that folder: {e}"))?;
    {
        let mut cfg = st.config.lock().unwrap();
        cfg.install_root = if root == st.default_root { None } else { Some(root) };
        cfg.root_chosen = true;
    }
    st.save()
}

/// Move every installed server (with its saves, logs and builds) to a new folder, on
/// any drive. Uses robocopy /MOVE, which copies then deletes and survives large trees.
#[tauri::command]
fn move_install_root(app: AppHandle, path: String) -> Result<(), String> {
    let st: Shared = app.state::<Shared>().inner().clone();
    if !st.busy.lock().unwrap().is_empty() {
        return Err("Wait for running tasks to finish first.".into());
    }
    let new_root = PathBuf::from(path.trim());
    let old_root = st.install_root();
    #[cfg(windows)]
    let same = new_root.display().to_string().trim_end_matches(['\\', '/']).eq_ignore_ascii_case(&old_root.display().to_string().trim_end_matches(['\\', '/']));
    #[cfg(target_os = "linux")]
    let same = new_root == old_root;
    if same {
        return Err("That's already the server folder.".into());
    }
    #[cfg(target_os = "linux")]
    let overlaps = new_root.starts_with(&old_root) || old_root.starts_with(&new_root);
    #[cfg(windows)]
    let overlaps = {
        let n = new_root.display().to_string().trim_end_matches(['\\', '/']).to_ascii_lowercase();
        let o = old_root.display().to_string().trim_end_matches(['\\', '/']).to_ascii_lowercase();
        n.starts_with(&format!("{o}\\")) || o.starts_with(&format!("{n}\\"))
    };
    if overlaps {
        return Err("Pick a folder that isn't inside the current one (or the other way around).".into());
    }
    for g in games::GAMES {
        for f in g.folders() {
            let to = new_root.join(&f);
            if to.exists() && std::fs::read_dir(&to).map(|mut d| d.next().is_some()).unwrap_or(false) {
                return Err(format!("{} already has a non-empty {f} folder.", new_root.display()));
            }
        }
    }
    spawn_task(app, "move", "Moving server files", move |ctx| {
        for g in games::GAMES {
            ensure_closed(ctx, g)?;
        }
        std::fs::create_dir_all(&new_root).map_err(|e| format!("Can't use that folder: {e}"))?;
        for g in games::GAMES {
            // Servers hold their executables open; stop them before moving.
            let _ = step_stop(ctx, g);
            for f in g.folders() {
                let from = old_root.join(&f);
                if !from.exists() {
                    continue;
                }
                ctx.phase(
                    "move",
                    &format!(
                        "Moving {}",
                        if f == g.id {
                            g.title.to_string()
                        } else {
                            format!("{} ({f})", g.title)
                        }
                    ),
                );
                let to = new_root.join(&f);
                #[cfg(windows)]
                {
                    let mut cmd = procs::command("robocopy.exe", &ctx.path_env);
                    cmd.arg(&from).arg(&to).args([
                        "/E", "/MOVE", "/COPY:DAT", "/DCOPY:DAT", "/R:2", "/W:1", "/NP", "/NDL",
                        "/NJH", "/NJS",
                    ]);
                    let out = procs::stream(cmd, |l| ctx.log(l))?;
                    if out.code >= 8 || out.code < 0 {
                        return Err(format!("Moving {} failed (robocopy {}). Nothing was deleted that wasn't copied; check the log.", g.title, out.code));
                    }
                    if from.exists() {
                        let _ = std::fs::remove_dir_all(&from);
                    }
                }
                #[cfg(target_os = "linux")]
                move_tree(&from, &to).map_err(|e| {
                    format!(
                        "Moving {} failed: {e}. The original files were kept.",
                        g.title
                    )
                })?;
            }
        }
        {
            let mut cfg = ctx.st.config.lock().unwrap();
            cfg.install_root = if new_root == ctx.st.default_root { None } else { Some(new_root.clone()) };
            cfg.root_chosen = true;
        }
        ctx.st.save()?;
        Ok(Outcome::Done(format!("Server files moved to {}.", new_root.display())))
    })
}

#[tauri::command]
async fn get_prereqs(st: State<'_, Shared>) -> Result<Vec<prereqs::Prereq>, String> {
    let st = st.inner().clone();
    tauri::async_runtime::spawn_blocking(move || prereqs::check(&st.tools, &st.path_env()))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn install_prereq(app: AppHandle, id: String) -> Result<(), String> {
    let label = format!("Installing {id}");
    spawn_task(app, "setup", &label, move |ctx| {
        #[cfg(target_os = "linux")]
        {
            return Err(prereqs::install_hint(&id));
        }
        #[cfg(windows)]
        {
        if id == "zig" {
            ctx.phase("install", "Installing Zig 0.16.0");
            let script = prereqs::zig_install_script(&ctx.st.tools);
            let mut cmd = procs::command("powershell.exe", &ctx.path_env);
            cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script]);
            let out = procs::stream(cmd, |l| ctx.log(l))?;
            if out.code != 0 {
                return Err(last_error(&out.tail, "Zig could not be installed."));
            }
            return Ok(Outcome::Done("Zig 0.16.0 installed.".into()));
        }
        let pkg = prereqs::winget_id(&id).ok_or("Unknown tool.")?;
        ctx.phase("install", &format!("Installing {pkg} with winget (Windows may ask for permission)"));
        let mut cmd = procs::command("winget", &ctx.path_env);
        cmd.args([
            "install", "--id", pkg, "-e", "--silent", "--accept-package-agreements",
            "--accept-source-agreements", "--disable-interactivity",
        ]);
        let out = procs::stream(cmd, |l| ctx.log(l))
            .map_err(|_| "winget isn't available. Install the App Installer from the Microsoft Store, or install the tool manually.".to_string())?;
        // winget returns a non-zero code when the package is already installed and current.
        if out.code != 0 && !out.tail.iter().any(|l| l.contains("already installed") || l.contains("No newer package")) {
            return Err(last_error(&out.tail, "The installer failed."));
        }
        Ok(Outcome::Done(format!("{pkg} installed.")))
        }
    })
}

/// Personal artwork folder: the platform's user data directory.
fn local_art_dir(game: &str) -> PathBuf {
    #[cfg(windows)]
    let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    #[cfg(target_os = "linux")]
    let local = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."));
    PathBuf::from(local).join("KaysanLauncher").join("backgrounds").join(game)
}

#[derive(Serialize)]
struct Artwork {
    path: String,
    name: String,
}

/// Background artwork for a game: the art shipped in its server checkout (Azurepro's
/// tuning art) plus anything in the personal folder. Only these folders are opened
/// to the window's asset protocol.
#[tauri::command]
fn artwork(app: AppHandle, st: State<'_, Shared>, game: String) -> Result<Vec<Artwork>, String> {
    let g = games::find(&game)?;
    let local = local_art_dir(g.id);
    let _ = std::fs::create_dir_all(&local);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for dir in [st.checkout(g).join(g.art_dir), local] {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        let _ = app.asset_protocol_scope().allow_directory(&dir, false);
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp")
            })
            .collect();
        files.sort();
        for p in files {
            let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
            // "<id>_<Name>" -> "Name" (Azurepro's naming), otherwise the file name.
            let name = match stem.split_once('_') {
                Some((id, rest)) if id.chars().all(|c| c.is_ascii_digit()) => rest.replace('_', " "),
                _ => stem.replace('_', " "),
            };
            // The same file in the checkout and the personal folder shows once.
            let key = p.file_name().map(|f| f.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
            if seen.insert(key) {
                out.push(Artwork { path: p.display().to_string(), name });
            }
        }
    }
    Ok(out)
}

#[tauri::command]
fn artwork_folder(game: String) -> Result<String, String> {
    let g = games::find(&game)?;
    let dir = local_art_dir(g.id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir.display().to_string())
}

#[tauri::command]
fn validate_client(st: State<'_, Shared>, game: String, path: String) -> Result<bool, String> {
    let g = games::find(&game)?;
    let branch = st.branch(g);
    Ok(client_ok(g, &branch, Some(path.trim().trim_matches('"'))))
}

static UPDATER: std::sync::LazyLock<selfupdate::Updater> = std::sync::LazyLock::new(selfupdate::Updater::new);

pub fn apply_update_from_args(args: &[String]) -> bool {
    selfupdate::apply_from_args(args)
}

pub fn compress_logs_from_args(args: &[String]) -> bool {
    logs::compress_from_args(args)
}

#[tauri::command]
fn self_update_status() -> selfupdate::UpdateStatus {
    UPDATER.status()
}

#[tauri::command]
fn self_update_check(app: AppHandle) {
    UPDATER.check(app);
}

#[tauri::command]
fn self_update_restart(app: AppHandle, st: State<'_, Shared>) -> Result<(), String> {
    if !st.busy.lock().unwrap().is_empty() {
        return Err("Wait for the running task to finish first.".into());
    }
    UPDATER.restart_now(&app)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    selfupdate::cleanup_stages();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            // One update check per launch, like AzureCTL.
            UPDATER.check(app.handle().clone());
            let config_path = app.path().app_config_dir()?.join("config.json");
            let local = app.path().app_local_data_dir()?;
            let state = AppState {
                config: Mutex::new(Config::load(&config_path)),
                config_path,
                default_root: local.join("servers"),
                tools: local.join("tools"),
                busy: Mutex::new(HashMap::new()),
                checked: Mutex::new(HashMap::new()),
                path_cache: Mutex::new(None),
                index: Mutex::new(clients::bundled_index()),
                cancel: Mutex::new(Default::default()),
            };
            let state: Shared = Arc::new(state);
            app.manage::<Shared>(state.clone());
            // Fresh client links from GitHub; the built-in copy is used until then.
            std::thread::spawn(move || state.refresh_index());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            overview,
            start,
            set_client,
            save_settings,
            set_inject,
            set_production,
            set_slim,
            get_prereqs,
            install_prereq,
            validate_client,
            artwork,
            choose_install_root,
            move_install_root,
            artwork_folder,
            self_update_status,
            self_update_check,
            self_update_restart,
            cancel_task
        ])
        .build(tauri::generate_context!())
        .expect("error while starting Kaysan Launcher")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                // Not on "Restart now": the launcher opens again right away.
                if UPDATER.status().phase != "installing" {
                    let st = app.state::<Shared>();
                    let cfg = st.config.lock().unwrap().clone();
                    if let Err(e) = logs::on_exit(&cfg, &st.config_path, &st.tools) {
                        eprintln!("Could not start compressing combat logs: {e}");
                    }
                }
                // A downloaded update installs after the launcher closes.
                UPDATER.on_exit();
            }
        });
}

#[cfg(test)]
mod pull_tests {
    use super::{plan_pull, PullPlan};
    use crate::git::{self, RepoStatus};
    use std::path::Path;
    use std::process::Command;

    fn st(ahead: u32, behind: u32, dirty: bool) -> RepoStatus {
        RepoStatus { installed: true, ahead, behind, dirty, ..Default::default() }
    }

    #[test]
    fn plans() {
        assert_eq!(plan_pull(&st(0, 0, false)), PullPlan::UpToDate);
        assert_eq!(plan_pull(&st(0, 3, false)), PullPlan::FastForward);
        assert_eq!(plan_pull(&st(96, 99, false)), PullPlan::Reset);
        assert_eq!(plan_pull(&st(2, 0, false)), PullPlan::Reset);
        assert_eq!(plan_pull(&st(0, 0, true)), PullPlan::UpToDate);
        assert!(matches!(plan_pull(&st(0, 3, true)), PullPlan::Blocked(_)));
        assert!(matches!(plan_pull(&st(96, 99, true)), PullPlan::Blocked(_)));
    }

    fn sh(dir: &Path, args: &[&str]) {
        let ok = Command::new("git").arg("-C").arg(dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"])
            .args(args).output().unwrap();
        assert!(ok.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&ok.stderr));
    }

    /// A purge on GitLab rewrites every commit; a clean clone must plan a reset and end up identical.
    #[test]
    fn rewritten_remote_is_reset() {
        let root = std::env::temp_dir().join(format!("kl-rewrite-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (origin, clone) = (root.join("origin"), root.join("clone"));
        std::fs::create_dir_all(&origin).unwrap();
        sh(&origin, &["init", "-q", "-b", "main"]);
        std::fs::write(origin.join("secret.txt"), "leak").unwrap();
        std::fs::write(origin.join("a.txt"), "1").unwrap();
        sh(&origin, &["add", "-A"]);
        sh(&origin, &["commit", "-q", "-m", "one"]);
        sh(&root, &["clone", "-q", origin.to_str().unwrap(), clone.to_str().unwrap()]);
        std::fs::write(clone.join("save.json"), "untracked save").unwrap();
        // Rewrite origin: drop secret.txt from history, then add a new commit.
        sh(&origin, &["rm", "-q", "secret.txt"]);
        sh(&origin, &["commit", "-q", "--amend", "-m", "one"]);
        std::fs::write(origin.join("a.txt"), "2").unwrap();
        sh(&origin, &["commit", "-q", "-am", "two"]);
        sh(&clone, &["fetch", "-q", "origin"]);
        let s = git::status(&clone, "main", &std::env::var("PATH").unwrap_or_default());
        assert_eq!((s.ahead, s.behind, s.dirty), (1, 2, false));
        assert_eq!(plan_pull(&s), PullPlan::Reset);
        sh(&clone, &["reset", "-q", "--hard", "origin/main"]);
        let s = git::status(&clone, "main", &std::env::var("PATH").unwrap_or_default());
        assert_eq!((s.ahead, s.behind, s.dirty), (0, 0, false));
        assert!(!clone.join("secret.txt").exists());
        assert_eq!(std::fs::read_to_string(clone.join("save.json")).unwrap(), "untracked save");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;

    /// The window shows "Loading…" until every game's status is read, so reading it must
    /// never wait on itself (a lock taken twice in one expression does).
    #[test]
    fn status_never_deadlocks() {
        let base = std::env::temp_dir().join(format!("status-test-{}", std::process::id()));
        let st = AppState {
            config: Mutex::new(Config::default()),
            config_path: base.join("config.json"),
            default_root: base.join("servers"),
            tools: base.join("tools"),
            busy: Mutex::new(HashMap::new()),
            checked: Mutex::new(HashMap::new()),
            path_cache: Mutex::new(None),
            index: Mutex::new(clients::bundled_index()),
            cancel: Mutex::new(Default::default()),
        };
        let g = games::find("kaysanrooms").unwrap();
        st.busy.lock().unwrap().insert(preload_key(g), "client_preload".into());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let all: Vec<_> = games::GAMES.iter().map(|g| status_of(&st, g, "")).collect();
            let _ = tx.send(all.iter().map(|s| (s.id, s.busy.is_some(), s.preloading)).collect::<Vec<_>>());
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("reading the status hung");
        assert_eq!(got, [("azurepro", false, false), ("kaysanrooms", false, true)]);
    }

    /// Off by default, and only a real production folder lets it be switched on.
    #[test]
    fn slim_needs_the_setting_and_a_production_folder() {
        assert!(!Config::default().game("kaysanrooms").slim);
        let old: Config = serde_json::from_str(r#"{"install_root": null, "games": {"kaysanrooms": {"client_path": "x", "branch": null}}}"#).unwrap();
        assert!(!old.games["kaysanrooms"].slim, "settings from older launchers stay valid, with it off");

        let base = std::env::temp_dir().join(format!("slim-switch-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let st = AppState {
            config: Mutex::new(old),
            config_path: base.join("config.json"),
            default_root: base.join("servers"),
            tools: base.join("tools"),
            busy: Mutex::new(HashMap::new()),
            checked: Mutex::new(HashMap::new()),
            path_cache: Mutex::new(None),
            index: Mutex::new(clients::bundled_index()),
            cancel: Mutex::new(Default::default()),
        };
        let g = games::find("kaysanrooms").unwrap();
        assert!(slim_switch(&st, games::find("azurepro").unwrap(), true).is_err());
        assert!(slim_switch(&st, g, true).unwrap_err().contains("production"));
        let production = base.join("ZenlessZoneZero Game");
        st.config.lock().unwrap().game(g.id).production_path = Some(production.display().to_string());
        assert!(slim_switch(&st, g, true).is_err(), "the folder is gone");
        std::fs::create_dir_all(production.join("ZenlessZoneZero_Data/StreamingAssets/Blocks")).unwrap();
        std::fs::write(production.join("ZenlessZoneZero.exe"), b"").unwrap();

        // A slim folder can't be used while the setting is off, nor the setting turned off while one is in use.
        let slim = base.join("slim");
        std::fs::create_dir_all(&slim).unwrap();
        std::fs::write(slim.join(".slim-install.json"), r#"{"direct": true}"#).unwrap();
        assert!(slim_production(&st, g).unwrap_err().contains("Settings"));
        slim_switch(&st, g, true).unwrap();
        assert_eq!(slim_production(&st, g).unwrap(), production);
        st.set_client_path(g, slim.display().to_string());
        assert!(slim_switch(&st, g, false).unwrap_err().contains("full client"));
        st.set_client_path(g, base.display().to_string());
        slim_switch(&st, g, false).unwrap();
        assert!(!st.slim_saved(g).enabled);
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod branch_folder_tests {
    use super::*;

    #[test]
    fn azurepro_branches_get_their_own_folders() {
        let az = games::find("azurepro").unwrap();
        assert_eq!(az.folder("main"), "azurepro");
        assert_eq!(az.folder("client-1.1"), "azurepro-client-1.1");
        assert_eq!(az.folders(), vec!["azurepro".to_string(), "azurepro-client-1.1".to_string()]);
        // kaysanrooms still switches one checkout.
        let kr = games::find("kaysanrooms").unwrap();
        assert_eq!(kr.folder("kaysanroomswithparse"), "kaysanrooms");
        assert_eq!(kr.folders(), vec!["kaysanrooms".to_string()]);
    }

    #[test]
    fn each_branch_only_takes_its_own_client() {
        let az = games::find("azurepro").unwrap();
        let dir = std::env::temp_dir().join(format!("branch-client-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let client = |name: &str, data: &str| {
            let d = dir.join(name);
            std::fs::create_dir_all(d.join(data)).unwrap();
            std::fs::write(d.join("GameAssembly.dll"), b"").unwrap();
            d.display().to_string()
        };
        let (jp, beta) = (client("jp", "AzurPromiliaJP_Data"), client("beta", "AzurPromilia_Data"));
        assert!(client_ok(az, "main", Some(&jp)));
        assert!(client_ok(az, "client-1.1", Some(&beta)));
        assert!(!client_ok(az, "main", Some(&beta)));
        assert!(!client_ok(az, "client-1.1", Some(&jp)));
        let why = client_problem(az, "client-1.1", Some(&jp)).unwrap();
        assert!(why.contains("JP 1.0.2") && why.contains("1.1 branch"), "{why}");
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(client_problem(az, "main", empty.to_str()).unwrap().contains("GameAssembly.dll"));
        // kaysanrooms only checks its exe, on either branch.
        let kr = games::find("kaysanrooms").unwrap();
        let zzz = dir.join("zzz");
        std::fs::create_dir_all(&zzz).unwrap();
        std::fs::write(zzz.join("ZenlessZoneZeroBeta.exe"), b"").unwrap();
        assert!(client_ok(kr, "kaysanroomswithparse", zzz.to_str()));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
