//! Launcher self-update, modelled on AzureCTL's updater.
//!
//! - One check per launch against GitHub's latest-release API.
//! - Each release has exactly one asset, `KaysanLauncher.exe`. Its size and SHA-256
//!   come from GitHub's own asset metadata (`digest`), so there are no manifests,
//!   checksum files or signing keys.
//! - The download is staged under %LOCALAPPDATA%\KaysanLauncher\Updates\<id>\ and
//!   verified (size, SHA-256, `MZ` header).
//! - When the launcher closes (or the user clicks Restart now), a copy of the running
//!   EXE is started from the stage with `--apply-update`; it waits for the launcher
//!   to exit, re-verifies the download and replaces the EXE with one same-volume rename.
//!   A failed replacement leaves the original EXE intact.
//! - Server checkouts, saves and settings are never touched.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};
use tauri::{AppHandle, Emitter};

const REPO_PATH: &str = "/kaysanna/kaysanlauncher/releases/download/";
const LATEST: &str = "https://api.github.com/repos/kaysanna/kaysanlauncher/releases/latest";
pub const ASSET: &str = "KaysanLauncher.exe";
const MAX_PACKAGE: u64 = 200 * 1024 * 1024;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

#[derive(Serialize, Deserialize, Clone)]
struct Manifest {
    version: String,
    url: String,
    sha256: String,
    size: u64,
}

#[derive(Serialize, Clone)]
pub struct UpdateStatus {
    /// idle | checking | downloading | ready | installing | current | failed
    pub phase: &'static str,
    pub text: String,
    pub version: Option<String>,
    pub progress: f32,
}

struct Inner {
    status: UpdateStatus,
    ready_stage: Option<PathBuf>,
    handed_off: bool,
    checking: bool,
}

pub struct Updater {
    inner: Mutex<Inner>,
}

pub const READY_TEXT: &str = "Update downloaded — Restart now to apply";

fn base_dir() -> PathBuf {
    let local = std::env::var("LOCALAPPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(local).join("KaysanLauncher")
}

fn stage_root() -> PathBuf {
    base_dir().join("Updates")
}

pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

fn parse_version(text: &str) -> Result<(u64, u64, u64), String> {
    let t = text.trim().trim_start_matches('v');
    let mut parts = t.split('.').map(|p| p.parse::<u64>());
    let major = parts.next().and_then(|r| r.ok()).ok_or("Invalid update version.")?;
    let minor = parts.next().and_then(|r| r.ok()).ok_or("Invalid update version.")?;
    let patch = parts.next().map(|r| r.unwrap_or(0)).unwrap_or(0);
    Ok((major, minor, patch))
}

fn check_asset_url(url: &str) -> Result<(), String> {
    let ok = url.starts_with("https://github.com/")
        && url["https://github.com".len()..].starts_with(REPO_PATH)
        && !url.contains('@')
        && !url.contains('#');
    if ok { Ok(()) } else { Err("Update link does not belong to the kaysanlauncher GitHub repository.".into()) }
}

fn validate(payload: &Path, m: &Manifest) -> Result<(), String> {
    let meta = std::fs::metadata(payload).map_err(|e| e.to_string())?;
    if meta.len() != m.size {
        return Err("Update download is incomplete.".into());
    }
    let mut f = std::fs::File::open(payload).map_err(|e| e.to_string())?;
    let mut hasher = Sha256::new();
    let mut head = [0u8; 2];
    let mut first = true;
    let mut buf = vec![0u8; 1 << 16];
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        if first && n >= 2 {
            head.copy_from_slice(&buf[..2]);
            first = false;
        }
        hasher.update(&buf[..n]);
    }
    let hex: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !hex.eq_ignore_ascii_case(&m.sha256) {
        return Err("Update checksum does not match.".into());
    }
    if head != *b"MZ" {
        return Err("Invalid Windows executable.".into());
    }
    Ok(())
}

pub fn log_error(msg: &str) {
    let dir = base_dir();
    let _ = std::fs::create_dir_all(&dir);
    let stamp = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let _ = std::fs::write(dir.join("update-error.txt"), format!("{stamp}\n{msg}"));
}

/// Remove finished stages, and abandoned ones older than a day.
pub fn cleanup_stages() {
    let Ok(entries) = std::fs::read_dir(stage_root()) else { return };
    let day = Duration::from_secs(86_400);
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let done = p.join("completed").exists();
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map(|age| age > day)
            .unwrap_or(false);
        if done || old {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

impl Updater {
    pub fn new() -> Self {
        Updater {
            inner: Mutex::new(Inner {
                status: UpdateStatus { phase: "idle", text: String::new(), version: None, progress: 0.0 },
                ready_stage: None,
                handed_off: false,
                checking: false,
            }),
        }
    }

    pub fn status(&self) -> UpdateStatus {
        self.inner.lock().unwrap().status.clone()
    }

    fn set(&self, app: &AppHandle, phase: &'static str, text: impl Into<String>, version: Option<String>, progress: f32) {
        let s = UpdateStatus { phase, text: text.into(), version, progress };
        self.inner.lock().unwrap().status = s.clone();
        let _ = app.emit("self-update", s);
    }

    /// Check GitHub and download a newer release in the background.
    pub fn check(&'static self, app: AppHandle) {
        {
            let mut g = self.inner.lock().unwrap();
            if g.checking || g.handed_off {
                return;
            }
            if g.ready_stage.is_some() {
                let v = g.status.version.clone();
                drop(g);
                self.set(&app, "ready", READY_TEXT, v, 1.0);
                return;
            }
            g.checking = true;
        }
        std::thread::spawn(move || {
            let result = self.check_inner(&app);
            if let Err(e) = result {
                log_error(&e);
                self.set(&app, "failed", "Update check failed — try again", None, 0.0);
            }
            self.inner.lock().unwrap().checking = false;
        });
    }

    fn check_inner(&self, app: &AppHandle) -> Result<(), String> {
        self.set(app, "checking", "Checking for updates…", None, 0.0);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout_read(Duration::from_secs(30))
            .user_agent(&format!("KaysanLauncher/{}", current_version()))
            .build();
        let resp = match agent.get(LATEST).set("Accept", "application/vnd.github+json").call() {
            Ok(r) => r,
            Err(ureq::Error::Status(404, _)) => {
                self.set(app, "current", "No updates available", None, 0.0);
                return Ok(());
            }
            Err(e) => return Err(e.to_string()),
        };
        let mut body = String::new();
        resp.into_reader().take(1024 * 1024).read_to_string(&mut body).map_err(|e| e.to_string())?;
        let release: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
        let tag = release["tag_name"].as_str().ok_or("Release has no tag.")?.to_string();
        if parse_version(&tag)? <= parse_version(current_version())? {
            self.set(app, "current", "Kaysan Launcher is up to date", None, 0.0);
            return Ok(());
        }
        if release["draft"].as_bool() == Some(true) || release["prerelease"].as_bool() == Some(true) {
            self.set(app, "current", "No updates available", None, 0.0);
            return Ok(());
        }
        let asset = release["assets"]
            .as_array()
            .and_then(|a| a.iter().find(|x| x["name"].as_str() == Some(ASSET)))
            .ok_or("Release has no KaysanLauncher.exe.")?;
        let digest = asset["digest"].as_str().unwrap_or("");
        let sha = digest.strip_prefix("sha256:").ok_or("Release executable has no SHA-256 digest.")?;
        let m = Manifest {
            version: tag.clone(),
            url: asset["browser_download_url"].as_str().unwrap_or("").to_string(),
            sha256: sha.to_string(),
            size: asset["size"].as_u64().unwrap_or(0),
        };
        check_asset_url(&m.url)?;
        if m.size == 0 || m.size > MAX_PACKAGE || m.sha256.len() != 64 || !m.sha256.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("Invalid update size or checksum.".into());
        }

        let id = format!("{:x}", SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos());
        let stage = stage_root().join(id);
        std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
        let cleanup = |e: String| {
            let _ = std::fs::remove_dir_all(&stage);
            e
        };
        std::fs::write(stage.join("update.json"), serde_json::to_string(&m).unwrap()).map_err(|e| cleanup(e.to_string()))?;
        self.set(app, "downloading", format!("Downloading {tag}…"), Some(tag.clone()), 0.0);

        let resp = agent.get(&m.url).call().map_err(|e| cleanup(e.to_string()))?;
        let payload = stage.join("update.exe");
        let mut out = std::fs::File::create_new(&payload).map_err(|e| cleanup(e.to_string()))?;
        let mut reader = resp.into_reader().take(m.size + 1);
        let mut buf = vec![0u8; 1 << 16];
        let (mut total, mut last_pct) = (0u64, -1i64);
        loop {
            let n = reader.read(&mut buf).map_err(|e| cleanup(e.to_string()))?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > m.size {
                return Err(cleanup("Update is too large.".into()));
            }
            out.write_all(&buf[..n]).map_err(|e| cleanup(e.to_string()))?;
            let pct = (total * 100 / m.size) as i64;
            if pct != last_pct {
                last_pct = pct;
                self.set(app, "downloading", format!("Downloading {tag} — {pct}%"), Some(tag.clone()), total as f32 / m.size as f32);
            }
        }
        drop(out);
        self.set(app, "downloading", format!("Verifying {tag}…"), Some(tag.clone()), 1.0);
        validate(&payload, &m).map_err(cleanup)?;
        self.inner.lock().unwrap().ready_stage = Some(stage);
        self.set(app, "ready", READY_TEXT, Some(tag), 1.0);
        Ok(())
    }

    /// Start the helper that swaps the EXE once this process exits.
    fn start_installer(&self, restart: bool) -> Result<(), String> {
        let mut g = self.inner.lock().unwrap();
        if g.handed_off {
            return Ok(());
        }
        let stage = g.ready_stage.clone().ok_or("No update is ready.")?;
        let current = std::env::current_exe().map_err(|e| e.to_string())?;
        let helper = stage.join("KaysanLauncher-update.exe");
        std::fs::copy(&current, &helper).map_err(|e| e.to_string())?;
        let mut cmd = std::process::Command::new(&helper);
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
            .current_dir(&stage)
            .arg("--apply-update")
            .arg(&current)
            .arg(std::process::id().to_string());
        if !restart {
            cmd.arg("--no-restart");
        }
        cmd.spawn().map_err(|e| format!("Could not start update installer: {e}"))?;
        g.handed_off = true;
        Ok(())
    }

    pub fn restart_now(&self, app: &AppHandle) -> Result<(), String> {
        if let Err(e) = self.start_installer(true) {
            log_error(&e);
            self.set(app, "ready", "Could not start installer — try Restart again", self.status().version, 1.0);
            return Err(e);
        }
        self.set(app, "installing", "Installing update…", self.status().version, 1.0);
        app.exit(0);
        Ok(())
    }

    /// The launcher is closing: install a downloaded update without restarting.
    pub fn on_exit(&self) {
        let ready = self.inner.lock().unwrap().ready_stage.is_some();
        if ready {
            if let Err(e) = self.start_installer(false) {
                log_error(&e);
            }
        }
    }
}

// ───────────────────── helper process: --apply-update ─────────────────────

fn wait_for_exit(pid: u32) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
    unsafe {
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !h.is_null() {
            WaitForSingleObject(h, 120_000);
            CloseHandle(h);
        }
    }
}

/// Runs instead of the app when started as `--apply-update <target exe> <pid> [--no-restart]`.
pub fn apply_from_args(args: &[String]) -> bool {
    if args.get(1).map(String::as_str) != Some("--apply-update") {
        return false;
    }
    if let Err(e) = apply(args) {
        log_error(&e);
    }
    true
}

fn apply(args: &[String]) -> Result<(), String> {
    let target = PathBuf::from(args.get(2).ok_or("Missing target.")?);
    let pid: u32 = args.get(3).and_then(|p| p.parse().ok()).ok_or("Missing process id.")?;
    let restart = !args.iter().any(|a| a == "--no-restart");
    let stage = std::env::current_exe().map_err(|e| e.to_string())?.parent().ok_or("No stage.")?.to_path_buf();
    if !stage.starts_with(stage_root()) {
        return Err("Update helper is not running from the update folder.".into());
    }
    wait_for_exit(pid);

    let m: Manifest = serde_json::from_str(&std::fs::read_to_string(stage.join("update.json")).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    check_asset_url(&m.url)?;
    let payload = stage.join("update.exe");
    validate(&payload, &m)?;
    if !target.is_file() {
        return Err("Original launcher executable was not found.".into());
    }
    let temp = target.with_extension(format!("exe.update-{}", std::process::id()));
    std::fs::copy(&payload, &temp).map_err(|e| e.to_string())?;
    // The old EXE can stay locked for a moment after its process exits.
    let mut result = Err(String::new());
    for _ in 0..40 {
        match std::fs::rename(&temp, &target) {
            Ok(()) => {
                result = Ok(());
                break;
            }
            Err(e) => {
                result = Err(format!("Could not replace the launcher: {e}"));
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
        return result;
    }
    let _ = std::fs::write(stage.join("completed"), b"");
    if restart {
        let _ = std::process::Command::new(&target).creation_flags(DETACHED_PROCESS).spawn();
    }
    Ok(())
}

#[cfg(test)]
mod regression_checks {
    use super::*;

    #[test]
    fn release_order_and_invalid_versions() {
        assert!(parse_version("v0.1.8").unwrap() > parse_version("0.1.7").unwrap());
        assert_eq!(parse_version("1.2").unwrap(), (1, 2, 0));
        assert!(parse_version("not-a-version").is_err());
    }

    #[test]
    fn update_urls_remain_in_the_launcher_release_repository() {
        assert!(check_asset_url("https://github.com/kaysanna/kaysanlauncher/releases/download/v0.1.8/KaysanLauncher.exe").is_ok());
        for url in [
            "http://github.com/kaysanna/kaysanlauncher/releases/download/v1/x.exe",
            "https://github.com.evil.test/kaysanna/kaysanlauncher/releases/download/v1/x.exe",
            "https://github.com/kaysanna/kaysanlauncher-evil/releases/download/v1/x.exe",
            "https://github.com/another/repo/releases/download/v1/x.exe",
            "https://user@github.com/kaysanna/kaysanlauncher/releases/download/v1/x.exe",
        ] {
            assert!(check_asset_url(url).is_err(), "accepted {url}");
        }
    }

    #[test]
    fn incomplete_tampered_and_non_executable_updates_are_refused() {
        let id = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("launcher-update-guards-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let payload = dir.join("fixture.exe");
        let bytes = b"MZ isolated fixture, never executed";
        std::fs::write(&payload, bytes).unwrap();
        let mut m = Manifest {
            version: "0.1.8".into(),
            url: "https://github.com/kaysanna/kaysanlauncher/releases/download/v0.1.8/KaysanLauncher.exe".into(),
            sha256: format!("{:x}", Sha256::digest(bytes)),
            size: bytes.len() as u64,
        };
        assert!(validate(&payload, &m).is_ok());
        m.size += 1;
        assert!(validate(&payload, &m).is_err());
        m.size -= 1;
        m.sha256 = "0".repeat(64);
        assert!(validate(&payload, &m).is_err());
        let not_exe = b"PK isolated archive";
        std::fs::write(&payload, not_exe).unwrap();
        m.size = not_exe.len() as u64;
        m.sha256 = format!("{:x}", Sha256::digest(not_exe));
        assert!(validate(&payload, &m).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
