//! Game client updates: an index of client downloads kept in the launcher's own repo
//! (`clients.json`), the installed client's version, resumable downloads, and applying
//! Zift deltas (`.ziff`) to the player's game folder.
//!
//! The index is read from GitHub on start and on every update check, so links can be
//! added without a launcher release; the copy built into the launcher is the fallback.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const INDEX_URL: &str = "https://raw.githubusercontent.com/kaysanna/kaysanlauncher/main/clients.json";
const BUNDLED_INDEX: &str = include_str!("../../clients.json");
/// Zift (AGPL-3.0, https://git.dynamibyte.com/DynamiByte/Zift), shipped unmodified.
const ZIFT: &[u8] = include_bytes!("../assets/zift/zift.exe");
/// aria2 1.37.0 (GPL-2.0, https://github.com/aria2/aria2), shipped unmodified.
#[cfg(windows)]
const ARIA2: &[u8] = include_bytes!("../assets/aria2/aria2c.exe");

// ───────────────────────────── index ─────────────────────────────

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Index {
    pub games: HashMap<String, GameIndex>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct GameIndex {
    /// File in the game folder holding the version, e.g. `version_info`.
    pub version_file: String,
    /// Text before the version number in that file, e.g. `CNBetaWin`.
    #[serde(default)]
    pub version_prefix: String,
    /// The client version the server needs.
    pub current: String,
    /// The next client version, offered as a download ahead of the server moving to it.
    /// Ignored once `current` has caught up.
    #[serde(default)]
    pub preload: Option<String>,
    pub full: Option<FullClient>,
    /// A full client packed as `.tar.zst`; used instead of `full` when present. It has its own
    /// key because launchers before 0.1.20 can only extract zips: they ignore this one instead
    /// of downloading the whole archive and then failing to open it.
    #[serde(default)]
    pub full_zst: Option<FullClient>,
    #[serde(default)]
    pub patches: Vec<Patch>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct FullClient {
    pub version: String,
    pub url: String,
    pub size: u64,
    /// Folder the client ends up in when the archive has no single top folder.
    pub folder: String,
    pub sha256: Option<String>,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Patch {
    pub from: String,
    pub to: String,
    pub url: String,
    /// Other places the same file can be downloaded from, tried in order after `url`.
    #[serde(default)]
    pub mirrors: Vec<String>,
    pub size: u64,
    /// `size` is only an estimate (the exact size wasn't known when the link was added);
    /// the server's reported size is used instead.
    #[serde(default)]
    pub approx: bool,
    pub sha256: Option<String>,
}

impl Patch {
    pub fn urls(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.url.as_str()).chain(self.mirrors.iter().map(String::as_str))
    }
}

// ─────────────────────────── link checks ───────────────────────────

/// Whether a download link still works. Community links come and go, so every link is
/// checked before a download starts.
#[derive(Debug, Clone, PartialEq)]
pub enum Link {
    /// Reachable; the size the server reports, if it says.
    Up(Option<u64>),
    /// Not usable right now, with a short reason for the player.
    Down(String),
}

fn host(url: &str) -> &str {
    url.split("://").nth(1).and_then(|r| r.split('/').next()).unwrap_or(url)
}

/// Ask for the first byte of `url` (works on servers that refuse HEAD).
pub fn probe(url: &str) -> Link {
    if !url.starts_with("https://") {
        return Link::Down("it isn't an HTTPS link".into());
    }
    check_link(url)
}

fn check_link(url: &str) -> Link {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(20)).build();
    match agent.get(url).set("User-Agent", "KaysanLauncher").set("Range", "bytes=0-0").call() {
        Ok(r) => {
            // 206: "bytes 0-0/<total>". 200: the server ignored Range and sends the whole file.
            let size = if r.status() == 206 {
                r.header("Content-Range").and_then(|v| v.rsplit('/').next()).and_then(|v| v.trim().parse().ok())
            } else {
                r.header("Content-Length").and_then(|v| v.trim().parse().ok())
            };
            Link::Up(size)
        }
        Err(ureq::Error::Status(code, _)) => Link::Down(match code {
            404 | 410 => format!("the file is gone (HTTP {code})"),
            401 | 403 | 451 => format!("access to the file was removed (HTTP {code})"),
            429 => "the site is limiting downloads right now (HTTP 429)".into(),
            _ if code >= 500 => format!("the site isn't working right now (HTTP {code})"),
            _ => format!("the site refused the download (HTTP {code})"),
        }),
        Err(ureq::Error::Transport(t)) => Link::Down(match t.kind() {
            ureq::ErrorKind::Dns => "the site no longer exists or can't be found".into(),
            ureq::ErrorKind::ConnectionFailed => "the site isn't responding".into(),
            _ => format!("the site can't be reached ({t})"),
        }),
    }
}

/// The first working link for a file, with its size; or, when every link is down, a
/// message for the player naming each host and why.
pub fn first_working<'a>(urls: impl IntoIterator<Item = &'a str>, expected: u64, approx: bool) -> Result<(&'a str, u64), String> {
    pick(urls, expected, approx, probe)
}

fn pick<'a>(urls: impl IntoIterator<Item = &'a str>, expected: u64, approx: bool, probe: impl Fn(&str) -> Link) -> Result<(&'a str, u64), String> {
    let mut reasons = Vec::new();
    for url in urls {
        match probe(url) {
            Link::Up(reported) => match reported {
                Some(s) if approx || s == expected => return Ok((url, s)),
                // A different size means the link now serves some other file.
                Some(s) => reasons.push(format!("{}: the file there has changed ({} instead of {})", host(url), gib(s), gib(expected))),
                None if approx => reasons.push(format!("{}: the size of the file is unknown", host(url))),
                None => return Ok((url, expected)),
            },
            Link::Down(why) => reasons.push(format!("{}: {why}", host(url))),
        }
    }
    Err(reasons.join("; "))
}

/// The player-facing message when a download link (and every mirror) is down.
pub fn link_down_message(what: &str, reasons: &str, fallback: &str) -> String {
    format!(
        "The download link for {what} is down. {reasons}. These links don't stay up forever. Ask in the Discord for a new link{fallback}."
    )
}

fn parse_index(json: &str) -> serde_json::Result<Index> {
    let mut index: Index = serde_json::from_str(json)?;
    for g in index.games.values_mut() {
        if g.full_zst.is_some() {
            g.full = g.full_zst.take();
        }
    }
    Ok(index)
}

pub fn bundled_index() -> Index {
    parse_index(BUNDLED_INDEX).expect("clients.json is valid")
}

pub fn fetch_index() -> Result<Index, String> {
    let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(20)).build();
    let body = agent
        .get(INDEX_URL)
        .set("User-Agent", "KaysanLauncher")
        .call()
        .map_err(|e| format!("Couldn't read the client index: {e}"))?
        .into_string()
        .map_err(|e| e.to_string())?;
    parse_index(&body).map_err(|e| format!("The client index is malformed: {e}"))
}

// ─────────────────────────── versions ───────────────────────────

fn parse(v: &str) -> Vec<u64> {
    v.split(['.', '-', '_']).map(|p| p.trim().parse().unwrap_or(0)).collect()
}

fn cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (x, y) = (parse(a), parse(b));
    for i in 0..x.len().max(y.len()) {
        let o = x.get(i).unwrap_or(&0).cmp(y.get(i).unwrap_or(&0));
        if o.is_ne() {
            return o;
        }
    }
    std::cmp::Ordering::Equal
}

/// The installed client's version, e.g. "3.4.5" from `version_info` = "CNBetaWin3.4.5".
pub fn installed_version(gi: &GameIndex, client: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(client.join(&gi.version_file)).ok()?;
    let raw = raw.trim();
    let v = raw.strip_prefix(gi.version_prefix.as_str()).unwrap_or(raw).trim();
    (!v.is_empty() && v.chars().next().is_some_and(|c| c.is_ascii_digit())).then(|| v.to_string())
}

/// Shortest run of patches from `from` to `to`.
pub fn chain<'a>(gi: &'a GameIndex, from: &str, to: &str) -> Option<Vec<&'a Patch>> {
    let mut queue = std::collections::VecDeque::from([(from.to_string(), Vec::<&Patch>::new())]);
    let mut seen = std::collections::HashSet::from([from.to_string()]);
    while let Some((at, path)) = queue.pop_front() {
        if cmp(&at, to).is_eq() {
            return Some(path);
        }
        for p in gi.patches.iter().filter(|p| cmp(&p.from, &at).is_eq()) {
            if seen.insert(p.to.clone()) {
                let mut next = path.clone();
                next.push(p);
                queue.push_back((p.to.clone(), next));
            }
        }
    }
    None
}

#[derive(Serialize, Clone)]
pub struct ClientUpdate {
    /// Version found in the chosen game folder, if any.
    pub version: Option<String>,
    /// Version the server needs.
    pub required: String,
    /// "current", "patch" (a ziff chain exists), "full" (only the full client helps),
    /// "newer" (client is ahead of the index), "unknown" (no folder / no version file) or
    /// "slim" (a slim client that Play brings to the required version).
    pub state: &'static str,
    pub steps: Vec<String>,
    pub patch_bytes: u64,
    pub full_version: Option<String>,
    pub full_bytes: Option<u64>,
    /// Every patch in `steps` is already on disk (preloaded), so updating only applies them.
    pub downloaded: bool,
    /// The next version, when it can be downloaded ahead of time.
    pub preload: Option<Preload>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Preload {
    pub version: String,
    pub bytes: u64,
    /// Downloaded; it's applied once the server needs it.
    pub ready: bool,
}

/// Where a client's patches are downloaded: next to the game folder, on the same drive.
pub fn downloads_dir(client: &Path) -> PathBuf {
    client.parent().unwrap_or(client).join("KaysanLauncher-downloads")
}

pub fn patch_file(downloads: &Path, p: &Patch) -> PathBuf {
    downloads.join(p.url.rsplit('/').next().filter(|s| s.ends_with(".ziff")).unwrap_or("update.ziff"))
}

fn downloaded(steps: &[&Patch], client: &Path) -> bool {
    let dir = downloads_dir(client);
    !steps.is_empty() && steps.iter().all(|p| !p.approx && is_complete(&patch_file(&dir, p), p.size))
}

/// The patches to fetch ahead of time for a client that's on the current version.
pub fn preload_steps<'a>(gi: &'a GameIndex, have: &str) -> Option<(&'a str, Vec<&'a Patch>)> {
    let next = gi.preload.as_deref()?;
    if cmp(have, &gi.current).is_ne() || cmp(next, &gi.current).is_le() {
        return None;
    }
    chain(gi, have, next).map(|steps| (next, steps))
}

pub fn assess(gi: &GameIndex, client: Option<&Path>) -> ClientUpdate {
    let version = client.and_then(|c| installed_version(gi, c));
    let mut u = ClientUpdate {
        version: version.clone(),
        required: gi.current.clone(),
        state: "unknown",
        steps: Vec::new(),
        patch_bytes: 0,
        full_version: gi.full.as_ref().map(|f| f.version.clone()),
        full_bytes: gi.full.as_ref().map(|f| f.size),
        downloaded: false,
        preload: None,
    };
    let (Some(v), Some(dir)) = (version, client) else { return u };
    u.preload = preload_steps(gi, &v).map(|(next, steps)| Preload {
        version: next.to_string(),
        bytes: steps.iter().map(|p| p.size).sum(),
        ready: downloaded(&steps, dir),
    });
    u.state = match cmp(&v, &gi.current) {
        std::cmp::Ordering::Equal => "current",
        std::cmp::Ordering::Greater => "newer",
        std::cmp::Ordering::Less => match chain(gi, &v, &gi.current) {
            Some(c) => {
                u.steps = c.iter().map(|p| format!("{} → {}", p.from, p.to)).collect();
                u.patch_bytes = c.iter().map(|p| p.size).sum();
                u.downloaded = downloaded(&c, dir);
                "patch"
            }
            None => "full",
        },
    };
    u
}

// ─────────────────────────── downloads ───────────────────────────

pub fn free_bytes(dir: &Path) -> Option<u64> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        // Walk up to a folder that exists (the target may not be created yet).
        let mut d = dir;
        while !d.exists() {
            d = d.parent()?;
        }
        let wide: Vec<u16> = d.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free = 0u64;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free)
    }
    #[cfg(target_os = "linux")]
    {
        let mut existing = dir;
        while !existing.exists() {
            existing = existing.parent()?;
        }
        let output = std::process::Command::new("df")
            .args(["-Pk", "--"])
            .arg(existing)
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        let line = String::from_utf8_lossy(&output.stdout)
            .lines()
            .last()?
            .to_string();
        line.split_whitespace().nth(3)?.parse::<u64>().ok()?.checked_mul(1024)
    }
}

pub fn gib(b: u64) -> String {
    format!("{:.2} GiB", b as f64 / 1024f64.powi(3))
}

pub struct Transfer<'a> {
    pub cancelled: &'a dyn Fn() -> bool,
    /// (bytes done, total, bytes per second)
    pub progress: &'a mut dyn FnMut(u64, u64, f64),
    pub log: &'a dyn Fn(&str),
}

pub const CANCELLED: &str = "Cancelled. The download is kept, so starting again resumes it.";

/// Download `url` to `dest`, resuming a previous `.part` file. Retries dropped
/// connections; fails only after repeated attempts make no progress.
pub fn download(url: &str, dest: &Path, size: u64, t: &mut Transfer) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err("Refusing a non-HTTPS download link.".into());
    }
    download_inner(url, dest, size, t)
}

fn download_inner(url: &str, dest: &Path, size: u64, t: &mut Transfer) -> Result<(), String> {
    if dest.metadata().map(|m| m.len() == size).unwrap_or(false) {
        (t.log)("Already downloaded.");
        return Ok(());
    }
    let part = PathBuf::from(format!("{}.part", dest.display()));
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(20))
        .timeout_read(Duration::from_secs(60))
        .build();
    let mut failures = 0;
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let have = part.metadata().map(|m| m.len()).unwrap_or(0);
        if have == size {
            break;
        }
        if have > size {
            let _ = std::fs::remove_file(&part);
            continue;
        }
        if (t.cancelled)() {
            return Err(CANCELLED.into());
        }
        let resp = agent.get(url).set("User-Agent", "KaysanLauncher").set("Range", &format!("bytes={have}-")).call();
        let resp = match resp {
            Ok(r) => r,
            Err(e) => {
                failures += 1;
                if failures >= 8 {
                    return Err(format!("The download keeps failing ({e}). Try again later; it resumes where it stopped."));
                }
                (t.log)(&format!("⚠ {e}; retrying"));
                std::thread::sleep(Duration::from_secs(3 * failures));
                continue;
            }
        };
        // 206: resuming. 200: the server sent the whole file, so start over.
        let resumed = resp.status() == 206;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&part)
            .map_err(|e| format!("Can't write {}: {e}", part.display()))?;
        let mut done = if resumed { have } else { 0 };
        if have > 0 {
            (t.log)(&if resumed { format!("Resuming at {}", gib(have)) } else { "The server can't resume; starting over".into() });
        }
        let mut reader = resp.into_reader();
        let (mut last, mut window_start, mut window_bytes) = (Instant::now(), Instant::now(), 0u64);
        let mut speed = 0.0;
        let result: Result<(), String> = loop {
            if (t.cancelled)() {
                let _ = file.flush();
                return Err(CANCELLED.into());
            }
            match reader.read(&mut buf) {
                Ok(0) => break Ok(()),
                Ok(n) => {
                    file.write_all(&buf[..n]).map_err(|e| format!("Writing the download failed: {e}"))?;
                    done += n as u64;
                    window_bytes += n as u64;
                    failures = 0;
                    let w = window_start.elapsed().as_secs_f64();
                    if w >= 2.0 {
                        speed = window_bytes as f64 / w;
                        window_start = Instant::now();
                        window_bytes = 0;
                    }
                    if last.elapsed() >= Duration::from_millis(250) {
                        (t.progress)(done, size, speed);
                        last = Instant::now();
                    }
                }
                Err(e) => break Err(e.to_string()),
            }
        };
        file.flush().map_err(|e| e.to_string())?;
        drop(file);
        if let Err(e) = result {
            failures += 1;
            if failures >= 8 {
                return Err(format!("The download keeps dropping ({e}). Try again later; it resumes where it stopped."));
            }
            (t.log)(&format!("⚠ Connection dropped ({e}); resuming"));
            std::thread::sleep(Duration::from_secs(2));
        }
    }
    (t.progress)(size, size, 0.0);
    std::fs::rename(&part, dest).map_err(|e| format!("Couldn't finish the download: {e}"))?;
    Ok(())
}

pub fn verify_sha256(file: &Path, expected: &str, t: &mut Transfer) -> Result<(), String> {
    let total = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut f = std::fs::File::open(file).map_err(|e| e.to_string())?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 4 << 20];
    let (mut done, mut last) = (0u64, Instant::now());
    loop {
        if (t.cancelled)() {
            return Err("Cancelled.".into());
        }
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        done += n as u64;
        if last.elapsed() >= Duration::from_millis(250) {
            (t.progress)(done, total, 0.0);
            last = Instant::now();
        }
    }
    let got: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if !got.eq_ignore_ascii_case(expected.trim()) {
        let _ = std::fs::remove_file(file);
        return Err("The download is corrupt (checksum mismatch) and was deleted. Try again.".into());
    }
    Ok(())
}

// ─────────────────────────── applying ───────────────────────────

/// Clear the read-only attribute on every file in the game folder; Zift can't
/// replace read-only files. Returns how many were changed.
pub fn clear_read_only(dir: &Path) -> Result<usize, String> {
    let mut changed = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| format!("Can't read {}: {e}", d.display()))?;
        for e in entries.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue; // never follow links out of the game folder
            }
            let p = e.path();
            if ft.is_dir() {
                stack.push(p);
            } else if let Ok(meta) = e.metadata() {
                let mut perm = meta.permissions();
                if perm.readonly() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    perm.set_readonly(false);
                    std::fs::set_permissions(&p, perm).map_err(|e| format!("Couldn't make {} writable: {e}", p.display()))?;
                    changed += 1;
                }
            }
        }
    }
    Ok(changed)
}

/// Write a bundled tool into the tools folder (again only when its bytes change).
fn bundled_tool(tools: &Path, folder: &str, name: &str, bytes: &[u8]) -> Result<PathBuf, String> {
    let dir = tools.join(folder);
    let exe = dir.join(name);
    let want = Sha256::digest(bytes);
    let current = std::fs::read(&exe).map(|b| Sha256::digest(&b) == want).unwrap_or(false);
    if !current {
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let tmp = dir.join(format!("{name}.tmp"));
        std::fs::write(&tmp, bytes).and_then(|_| std::fs::rename(&tmp, &exe)).map_err(|e| format!("Couldn't set up {name}: {e}"))?;
    }
    Ok(exe)
}

pub fn zift_exe(tools: &Path) -> Result<PathBuf, String> {
    bundled_tool(tools, "zift", "zift.exe", ZIFT)
}

pub fn aria2_exe(tools: &Path) -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        bundled_tool(tools, "aria2", "aria2c.exe", ARIA2)
    }
    #[cfg(target_os = "linux")]
    {
        let _ = tools;
        let path = std::env::var_os("PATH").unwrap_or_default();
        std::env::split_paths(&path)
            .map(|dir| dir.join("aria2c"))
            .find(|p| p.is_file())
            .ok_or_else(|| {
                "aria2c is required for game client downloads. Install aria2 with your Linux package manager.".into()
            })
    }
}

// ─────────────────────────── aria2 ───────────────────────────

fn aria2_control(dest: &Path) -> PathBuf {
    PathBuf::from(format!("{}.aria2", dest.display()))
}

/// The file is fully downloaded (aria2 removes its control file when it finishes).
pub fn is_complete(dest: &Path, size: u64) -> bool {
    dest.metadata().map(|m| m.len() == size).unwrap_or(false) && !aria2_control(dest).exists()
}

/// Bytes already on disk for an unfinished download (for the free-space check).
pub fn partial_bytes(dest: &Path) -> u64 {
    if aria2_control(dest).exists() {
        dest.metadata().map(|m| m.len()).unwrap_or(0)
    } else {
        std::fs::metadata(format!("{}.part", dest.display())).map(|m| m.len()).unwrap_or(0)
    }
}

/// "537MiB" / "2.8GiB" / "512KiB" / "100B" -> bytes.
fn aria2_size(s: &str) -> Option<f64> {
    let (num, mul) = [("GiB", 1024f64.powi(3)), ("MiB", 1024f64.powi(2)), ("KiB", 1024.0), ("B", 1.0)]
        .iter()
        .find_map(|(u, m)| s.strip_suffix(u).map(|n| (n, *m)))?;
    num.parse::<f64>().ok().map(|n| n * mul)
}

/// (bytes done, bytes per second) from a readout such as
/// `[#fb4849 537MiB/2.8GiB(18%) CN:16 DL:108MiB ETA:21s]`.
pub fn aria2_progress(line: &str) -> Option<(f64, f64)> {
    let inner = line.trim().strip_prefix("[#")?.strip_suffix(']')?;
    let mut parts = inner.split_whitespace().skip(1);
    let done = aria2_size(parts.next()?.split('/').next()?)?;
    let speed = inner.split_whitespace().find_map(|w| w.strip_prefix("DL:")).and_then(aria2_size).unwrap_or(0.0);
    Some((done, speed))
}

/// Download with aria2 (16 connections, resumable through its `.aria2` control file).
pub fn download_aria2(aria2: &Path, path_env: &str, url: &str, dest: &Path, size: u64, t: &mut Transfer) -> Result<(), String> {
    use std::process::Stdio;
    if !url.starts_with("https://") {
        return Err("Refusing a non-HTTPS download link.".into());
    }
    if is_complete(dest, size) {
        (t.log)("Already downloaded.");
        return Ok(());
    }
    // A leftover from the built-in downloader isn't resumable by aria2.
    let _ = std::fs::remove_file(format!("{}.part", dest.display()));
    let dir = dest.parent().ok_or("Bad download folder.")?;
    let name = dest.file_name().ok_or("Bad download name.")?;
    let mut cmd = crate::procs::command(&aria2.display().to_string(), path_env);
    cmd.args([
        "--no-conf=true",
        "--continue=true",
        "--max-connection-per-server=16",
        "--split=16",
        "--min-split-size=4M",
        "--file-allocation=none",
        // Save resume state often: Cancel stops aria2 abruptly.
        "--auto-save-interval=3",
        "--max-tries=10",
        "--retry-wait=5",
        "--connect-timeout=20",
        "--timeout=60",
        "--summary-interval=1",
        "--console-log-level=warn",
        "--download-result=hide",
        "--enable-color=false",
        "--auto-file-renaming=false",
        "--allow-overwrite=true",
    ]);
    // Closing the launcher mid-download must not leave aria2 writing the same file.
    cmd.arg(format!("--stop-with-process={}", std::process::id()));
    cmd.arg("-d").arg(dir).arg("-o").arg(name).arg(url);
    let child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            // e.g. blocked by antivirus: fall back to the built-in single-connection downloader.
            (t.log)(&format!("⚠ aria2 couldn't start ({e}); using the built-in downloader"));
            return download(url, dest, size, t);
        }
    };
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    for pipe in [
        child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
        child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>),
    ]
    .into_iter()
    .flatten()
    {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut pending = Vec::new();
            let mut buf = [0u8; 4096];
            let mut pipe = pipe;
            while let Ok(n) = pipe.read(&mut buf) {
                if n == 0 {
                    break;
                }
                for &b in &buf[..n] {
                    if b == b'\n' || b == b'\r' {
                        if !pending.is_empty() {
                            let _ = tx.send(String::from_utf8_lossy(&pending).trim().to_string());
                            pending.clear();
                        }
                    } else {
                        pending.push(b);
                    }
                }
            }
        });
    }
    drop(tx);
    let mut errors: Vec<String> = Vec::new();
    let status = loop {
        if (t.cancelled)() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(CANCELLED.into());
        }
        match rx.recv_timeout(Duration::from_millis(200)) {
            Ok(line) => {
                if let Some((done, speed)) = aria2_progress(&line) {
                    (t.progress)((done as u64).min(size), size, speed);
                } else if line.contains("ERROR") || line.contains("errorCode") || line.starts_with("Exception") {
                    (t.log)(&line);
                    errors.push(line);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break child.wait().map_err(|e| e.to_string())?,
        }
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
    };
    if !status.success() {
        let why = errors.last().cloned().unwrap_or_else(|| format!("aria2 exited with code {}", status.code().unwrap_or(-1)));
        return Err(format!("The download failed ({why}). Try again; it resumes where it stopped."));
    }
    if !is_complete(dest, size) {
        let got = dest.metadata().map(|m| m.len()).unwrap_or(0);
        return Err(format!("The download finished with the wrong size ({got} of {size} bytes). Try again."));
    }
    (t.progress)(size, size, 0.0);
    Ok(())
}

/// Percent from a Zift progress line such as
/// `Applying:  [#####----]  41%  1.2 GiB/2.9 GiB  files 10/30`.
pub fn zift_percent(line: &str) -> Option<(&'static str, f64)> {
    let stage = if line.starts_with("Applying:") {
        "apply"
    } else if line.starts_with("Checking:") {
        "check"
    } else {
        return None;
    };
    let pct = line.split_whitespace().find_map(|w| w.strip_suffix('%').and_then(|n| n.parse::<f64>().ok()))?;
    Some((stage, pct))
}

/// Unity's crash reporter. Players delete it; the game runs without it, and Zift still
/// updates every other file when it's missing.
const CRASH_REPORTER: &str = "UnityCrashHandler64.exe";

#[derive(Debug, PartialEq)]
pub enum ZiftResult {
    Applied,
    /// Everything was updated except the crash reporter, which isn't in the folder.
    NoCrashReporter,
    /// The first error that matters, or None when Zift gave no reason.
    Failed(Option<String>),
}

/// What a finished Zift run means, from its exit code and output. Its errors look like
/// `Error: Checking source: data/a.blk (MissingRequiredSource)`.
pub fn zift_result(code: i32, screen: &[String]) -> ZiftResult {
    let finished_with_errors = screen.iter().any(|l| l.contains("Completed with errors"));
    if code == 0 && !finished_with_errors {
        return ZiftResult::Applied;
    }
    let errors: Vec<&str> = screen.iter().filter_map(|l| l.trim_start().strip_prefix("Error:")).map(str::trim).collect();
    // "<stage>: <file> (<reason>)"
    let about_reporter = |e: &str| e.split_once(": ").and_then(|(_, f)| f.rsplit_once(" (")).is_some_and(|(f, _)| f == CRASH_REPORTER);
    match errors.iter().find(|e| !about_reporter(e)) {
        Some(e) => ZiftResult::Failed(Some(e.to_string())),
        // Only a run that got to the end counts; one that stopped early may have skipped files.
        None if finished_with_errors && !errors.is_empty() => ZiftResult::NoCrashReporter,
        None => ZiftResult::Failed(errors.first().map(|e| e.to_string())),
    }
}

/// Zift keeps resume state in `<game>\.zift-work`.
pub fn zift_work(client: &Path) -> PathBuf {
    client.join(".zift-work")
}

/// Delete Zift's working folder. Returns whether there was one.
pub fn remove_zift_work(client: &Path) -> Result<bool, String> {
    let w = zift_work(client);
    if !w.exists() {
        return Ok(false);
    }
    std::fs::remove_dir_all(&w).map_err(|e| format!("Couldn't remove {}: {e}", w.display()))?;
    Ok(true)
}

/// Next to a downloaded ziff while the launcher is applying it, so a leftover
/// .zift-work can be told apart from this apply's own (resumable) one.
pub fn apply_marker(ziff: &Path) -> PathBuf {
    PathBuf::from(format!("{}.applying", ziff.display()))
}

// ─────────────────────────── full client ───────────────────────────

/// Extract the full-client archive (`.zip` or `.tar.zst`) into `dest`. Returns the game folder.
pub fn extract(archive: &Path, dest: &Path, folder: &str, t: &mut Transfer) -> Result<PathBuf, String> {
    let name = archive.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if name.ends_with(".tar.zst") || name.ends_with(".tzst") {
        extract_tar_zst(archive, dest, folder, t)
    } else {
        extract_zip(archive, dest, folder, t)
    }
}

/// Counts the compressed bytes read: a `.tar.zst` doesn't say how big it is unpacked, so
/// progress follows the archive itself.
struct Counted<R> {
    inner: R,
    read: std::rc::Rc<std::cell::Cell<u64>>,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.set(self.read.get() + n as u64);
        Ok(n)
    }
}

/// The path inside the archive without `./`, or None if it could leave the game folder.
fn tar_path(path: &Path) -> Option<PathBuf> {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            // ':' would be a drive or an alternate data stream on Windows.
            Component::Normal(n) if !n.to_string_lossy().contains(':') => out.push(n),
            _ => return None,
        }
    }
    Some(out)
}

fn extract_tar_zst(archive: &Path, dest: &Path, folder: &str, t: &mut Transfer) -> Result<PathBuf, String> {
    let file = std::fs::File::open(archive).map_err(|e| e.to_string())?;
    let total = file.metadata().map_err(|e| e.to_string())?.len();
    if let Some(free) = free_bytes(dest) {
        // Game files barely compress, so the archive's size is close to the unpacked size.
        if free < total + (1 << 30) {
            return Err(format!("Not enough space to extract: needs about {}, {} free.", gib(total), gib(free)));
        }
    }
    let read = std::rc::Rc::new(std::cell::Cell::new(0u64));
    let counted = Counted { inner: file, read: read.clone() };
    let mut zstd = zstd::stream::read::Decoder::new(counted).map_err(|e| format!("The archive can't be read: {e}"))?;
    // Accept archives made with `zstd --long`, which need a bigger window than the default.
    zstd.window_log_max(31).map_err(|e| e.to_string())?;
    let mut tar = tar::Archive::new(zstd);
    let mut tops = std::collections::HashSet::new();
    let mut files_at_top = false;
    // A stream can't be looked through first, so everything goes into dest/<folder>, except
    // when the archive already wraps the game in a folder of that name.
    let mut root: Option<PathBuf> = None;
    let mut last = Instant::now();
    let mut buf = vec![0u8; 1 << 20];
    for entry in tar.entries().map_err(|e| format!("The archive can't be read: {e}"))? {
        if (t.cancelled)() {
            return Err("Cancelled. Starting again re-extracts from the downloaded archive.".into());
        }
        let mut e = entry.map_err(|e| format!("The archive is damaged: {e}"))?;
        let rel = e.path().ok().and_then(|p| tar_path(&p)).ok_or("The archive contains an unsafe path.")?;
        let Some(first) = rel.components().next().map(|c| c.as_os_str().to_os_string()) else { continue };
        let kind = e.header().entry_type();
        if !kind.is_dir() && !kind.is_file() {
            return Err(format!("The archive contains something other than files and folders ({}).", rel.display()));
        }
        let root = root.get_or_insert_with(|| {
            if first.to_string_lossy().eq_ignore_ascii_case(folder) { dest.to_path_buf() } else { dest.join(folder) }
        });
        files_at_top |= kind.is_file() && rel.components().count() == 1;
        tops.insert(first);
        let out = root.join(&rel);
        if kind.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| format!("Can't write {}: {e}", out.display()))?;
        loop {
            if (t.cancelled)() {
                return Err("Cancelled. Starting again re-extracts from the downloaded archive.".into());
            }
            let n = e.read(&mut buf).map_err(|err| format!("The archive is damaged ({}): {err}", rel.display()))?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n]).map_err(|e| format!("Writing {} failed: {e}", out.display()))?;
            if last.elapsed() >= Duration::from_millis(250) {
                (t.progress)(read.get().min(total), total.max(1), 0.0);
                last = Instant::now();
            }
        }
    }
    // Read to the very end, so a cut-off archive or a bad checksum is noticed.
    std::io::copy(&mut tar.into_inner(), &mut std::io::sink()).map_err(|e| format!("The archive is damaged: {e}"))?;
    let root = root.ok_or("The archive is empty.")?;
    (t.progress)(total, total.max(1), 0.0);
    Ok(match (files_at_top, tops.len()) {
        (false, 1) => root.join(tops.into_iter().next().unwrap()),
        _ => root,
    })
}

fn extract_zip(zip_path: &Path, dest: &Path, folder: &str, t: &mut Transfer) -> Result<PathBuf, String> {
    let f = std::fs::File::open(zip_path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("The archive can't be read: {e}"))?;
    // A single top folder (CNBetaWin3.5.0/...) becomes the game folder as is;
    // otherwise everything goes into dest/<folder>.
    let mut tops = std::collections::HashSet::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let e = zip.by_index_raw(i).map_err(|e| e.to_string())?;
        let name = e.enclosed_name().ok_or("The archive contains an unsafe path.")?;
        if let Some(first) = name.components().next() {
            tops.insert(first.as_os_str().to_os_string());
        }
        total += e.size();
    }
    let single_top = tops.len() == 1 && (0..zip.len()).any(|i| zip.by_index_raw(i).map(|e| e.enclosed_name().map(|n| n.components().count() > 1).unwrap_or(false)).unwrap_or(false));
    let (root, game) = if single_top {
        let top = tops.into_iter().next().unwrap();
        (dest.to_path_buf(), dest.join(top))
    } else {
        (dest.join(folder), dest.join(folder))
    };
    if let Some(free) = free_bytes(dest) {
        if free < total + (1 << 30) {
            return Err(format!("Not enough space to extract: needs {}, {} free.", gib(total), gib(free)));
        }
    }
    let mut done = 0u64;
    let mut last = Instant::now();
    let mut buf = vec![0u8; 1 << 20];
    for i in 0..zip.len() {
        if (t.cancelled)() {
            return Err("Cancelled. Starting again re-extracts from the downloaded archive.".into());
        }
        let mut e = zip.by_index(i).map_err(|e| format!("The archive is damaged: {e}"))?;
        let rel = e.enclosed_name().ok_or("The archive contains an unsafe path.")?;
        let out = root.join(&rel);
        if e.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(p) = out.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&out).map_err(|e| format!("Can't write {}: {e}", out.display()))?);
        loop {
            let n = e.read(&mut buf).map_err(|err| format!("The archive is damaged ({}): {err}", rel.display()))?;
            if n == 0 {
                break;
            }
            w.write_all(&buf[..n]).map_err(|e| format!("Writing {} failed: {e}", out.display()))?;
            done += n as u64;
            if last.elapsed() >= Duration::from_millis(250) {
                (t.progress)(done, total.max(1), 0.0);
                last = Instant::now();
            }
        }
        w.flush().map_err(|e| e.to_string())?;
    }
    (t.progress)(total, total.max(1), 0.0);
    Ok(game)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gi() -> GameIndex {
        bundled_index().games.remove("kaysanrooms").expect("kaysanrooms entry")
    }

    /// Answers `/ok` with a 1000-byte file (206 + Content-Range), `/gone` with 404.
    fn link_server() -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let mut stream = stream;
                let mut buf = [0u8; 2048];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let reply = if req.starts_with("GET /ok ") {
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 0-0/1000\r\nContent-Length: 1\r\nConnection: close\r\n\r\nx".to_string()
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                };
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        format!("http://{addr}")
    }

    #[test]
    fn dead_links_fall_back_to_mirrors_and_explain_themselves() {
        let base = link_server();
        let (ok, gone) = (format!("{base}/ok"), format!("{base}/gone"));
        assert_eq!(check_link(&ok), Link::Up(Some(1000)));
        assert!(matches!(check_link(&gone), Link::Down(ref w) if w.contains("404")));
        // A dead primary falls back to the working mirror.
        assert_eq!(pick([gone.as_str(), ok.as_str()], 1000, false, check_link), Ok((ok.as_str(), 1000)));
        // Every link down: one reason per host.
        let err = pick([gone.as_str(), gone.as_str()], 1000, false, check_link).unwrap_err();
        assert_eq!(err.matches("the file is gone (HTTP 404)").count(), 2);
        // A link serving a different file is not used, unless the listed size is only an estimate.
        assert!(pick([ok.as_str()], 999, false, check_link).unwrap_err().contains("changed"));
        assert_eq!(pick([ok.as_str()], 999, true, check_link), Ok((ok.as_str(), 1000)));
        // Nothing listening there at all.
        let closed = { let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap(); format!("http://{}/x", l.local_addr().unwrap()) };
        assert!(matches!(check_link(&closed), Link::Down(_)));
        assert!(matches!(probe("http://example.com/x"), Link::Down(_)), "non-HTTPS links are refused");
        let msg = link_down_message("the 3.4.3 → 3.4.4 update", "zzz.adri.moe: the file is gone (HTTP 404)", "");
        assert!(msg.contains("is down") && msg.contains("Discord"));
    }

    /// Network check of the listed links: `cargo test --lib live_links -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn live_links() {
        let idx = bundled_index();
        for p in &idx.games["kaysanrooms"].patches {
            match first_working(p.urls(), p.size, p.approx) {
                Ok((url, size)) => println!("{} → {}: up ({url}, {size} bytes)", p.from, p.to),
                Err(why) => println!("{} → {}: {}", p.from, p.to, link_down_message(&format!("the {} → {} update", p.from, p.to), &why, ", or use Install new client to download the full 3.5.3 client")),
            }
        }
    }

    #[test]
    fn bundled_index_chains_old_clients_to_current() {
        let idx = bundled_index();
        let gi = &idx.games["kaysanrooms"];
        let steps = chain(gi, "3.4.1", &gi.current).expect("3.4.1 reaches the current client");
        assert_eq!(steps.iter().map(|p| p.to.as_str()).collect::<Vec<_>>(), ["3.4.2", "3.4.3", "3.4.4", "3.4.5", "3.5.0", "3.5.1", "3.5.2", "3.5.3"]);
        assert_eq!(steps[0].urls().count(), 2, "3.4.1 → 3.4.2 has a mirror");
        assert!(gi.patches.iter().all(|p| p.url.starts_with("https://") && p.size > 0));
    }

    #[test]
    fn index_parses_and_chains() {
        let g = gi();
        assert_eq!(g.current, "3.5.3");
        assert!(g.preload.is_none());
        let full = g.full.as_ref().expect("fullZst is used as the full client");
        assert!(full.version == "3.5.3" && full.url.ends_with("/CNBetaWin3.5.3.tar.zst"));
        let c = chain(&g, "3.5.0", "3.5.1").unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(chain(&g, "3.4.5", "3.5.2").unwrap().len(), 3);
        assert!(chain(&g, "3.4.0", "3.5.2").is_none());
        assert_eq!(chain(&g, "3.5.2", "3.5.2").unwrap().len(), 0);
        assert_eq!(chain(&g, "3.5.1", "3.5.2").unwrap().len(), 1);
        assert_eq!(chain(&g, "3.5.2", "3.5.3").unwrap().len(), 1);
    }

    #[test]
    fn assess_reads_version_info() {
        let g = gi();
        let dir = std::env::temp_dir().join(format!("clients-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let check = |v: &str| {
            std::fs::write(dir.join("version_info"), v).unwrap();
            assess(&g, Some(&dir)).state
        };
        assert_eq!(check("CNBetaWin3.5.3"), "current");
        assert_eq!(check("CNBetaWin3.5.2"), "patch");
        assert_eq!(check("CNBetaWin3.5.1"), "patch");
        assert_eq!(check("CNBetaWin3.5.0"), "patch");
        assert_eq!(check("CNBetaWin3.4.5\r\n"), "patch");
        assert_eq!(check("CNBetaWin3.3.0"), "full");
        assert_eq!(check("CNBetaWin3.6.0"), "newer");
        std::fs::remove_file(dir.join("version_info")).unwrap();
        assert_eq!(assess(&g, Some(&dir)).state, "unknown");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preload_waits_for_the_server_then_is_reused() {
        let base = std::env::temp_dir().join(format!("preload-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let client = base.join("client");
        std::fs::create_dir_all(&client).unwrap();
        let mut g = gi();
        g.current = "3.5.2".into();
        g.preload = Some("3.5.3".into());
        let size = {
            let p = g.patches.iter_mut().find(|p| p.to == "3.5.3").unwrap();
            p.size = 4;
            p.size
        };
        let has = |v: &str| std::fs::write(client.join("version_info"), format!("CNBetaWin{v}")).unwrap();

        // Only a client on the current version is offered it.
        has("3.5.1");
        assert_eq!(assess(&g, Some(&client)).preload, None);
        has("3.5.2");
        let offer = |ready| Some(Preload { version: "3.5.3".into(), bytes: size, ready });
        assert_eq!(assess(&g, Some(&client)).preload, offer(false));

        // A partial download isn't ready; a finished one is, and the client stays playable.
        let dir = downloads_dir(&client);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("zzz-3.5.2-3.5.3.ziff");
        std::fs::write(&file, b"ab").unwrap();
        assert_eq!(assess(&g, Some(&client)).preload, offer(false));
        std::fs::write(&file, b"abcd").unwrap();
        let u = assess(&g, Some(&client));
        assert_eq!((u.state, u.preload), ("current", offer(true)));

        // The server moves: the preloaded file is the update, and there's nothing left to preload.
        g.current = "3.5.3".into();
        let u = assess(&g, Some(&client));
        assert_eq!((u.state, u.downloaded, u.preload), ("patch", true, None));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Network test (run with --ignored): cancel a real ziff download partway, then
    /// check the restart resumes rather than starting over.
    #[test]
    #[ignore]
    fn aria2_cancel_and_resume() {
        let dir = std::env::temp_dir().join(format!("aria-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let aria2 = aria2_exe(&dir.join("tools")).unwrap();
        let dest = dir.join("t.ziff");
        let (url, size) = ("https://zzz.adri.moe/zzz-3.4.5-3.5.0.ziff", 3060960595u64);
        let path = std::env::var("PATH").unwrap_or_default();
        let started = Instant::now();
        let mut first = 0u64;
        let r = download_aria2(&aria2, &path, url, &dest, size, &mut Transfer {
            cancelled: &|| started.elapsed() > Duration::from_secs(8),
            progress: &mut |d, _, _| first = d,
            log: &|l| eprintln!("{l}"),
        });
        assert_eq!(r.unwrap_err(), CANCELLED);
        assert!(first > 0 && aria2_control(&dest).exists(), "first run got {first}");
        let mut resumed_at = None;
        let started = Instant::now();
        let r = download_aria2(&aria2, &path, url, &dest, size, &mut Transfer {
            cancelled: &|| started.elapsed() > Duration::from_secs(3),
            progress: &mut |d, _, _| { resumed_at.get_or_insert(d); },
            log: &|l| eprintln!("{l}"),
        });
        assert!(r.is_err());
        eprintln!("first run reached {first}, second started at {resumed_at:?}");
        assert!(resumed_at.unwrap() >= first / 2, "restarted from scratch");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_aria2_progress() {
        let (d, s) = aria2_progress("[#fb4849 537MiB/2.8GiB(18%) CN:16 DL:108MiB ETA:21s]").unwrap();
        assert_eq!(d, 537.0 * 1024.0 * 1024.0);
        assert_eq!(s, 108.0 * 1024.0 * 1024.0);
        assert_eq!(aria2_progress("[#fb4849 2.8GiB/2.8GiB(98%) CN:16 DL:136MiB]").unwrap().0, 2.8 * 1024f64.powi(3));
        assert!(aria2_progress("FILE: C:/x").is_none());
    }

    #[test]
    fn parses_zift_progress() {
        assert_eq!(zift_percent("Applying:            [####---] 41%  1 GiB/2 GiB  files 2/3"), Some(("apply", 41.0)));
        assert_eq!(zift_percent("Checking:            [#########################] 100%  files 5/5"), Some(("check", 100.0)));
        assert_eq!(zift_percent("Applying..."), None);
    }

    /// A local HTTP server that honours Range and cuts the first response short, so
    /// the download has to resume.
    fn flaky_server(body: Vec<u8>) -> String {
        use std::io::BufRead;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        std::thread::spawn(move || {
            for (n, s) in l.incoming().enumerate() {
                let mut s = s.unwrap();
                let mut r = std::io::BufReader::new(s.try_clone().unwrap());
                let mut start = 0usize;
                loop {
                    let mut line = String::new();
                    if r.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        start = v.trim().trim_end_matches('-').parse().unwrap_or(0);
                    }
                }
                let rest = &body[start..];
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{}\r\nConnection: close\r\n\r\n",
                    rest.len(),
                    body.len() - 1,
                    body.len()
                );
                let _ = s.write_all(head.as_bytes());
                // First connection: send a third, then hang up.
                let send = if n == 0 { &rest[..rest.len() / 3] } else { rest };
                let _ = s.write_all(send);
            }
        });
        format!("http://{addr}/file.ziff")
    }

    #[test]
    fn download_resumes_after_a_drop() {
        let body: Vec<u8> = (0..3_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let url = flaky_server(body.clone());
        let dir = std::env::temp_dir().join(format!("dl-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dest = dir.join("file.ziff");
        let logs = std::cell::RefCell::new(Vec::new());
        let mut seen = 0u64;
        // Only HTTPS is allowed for real links; the test server is plain HTTP.
        assert!(download(&url, &dest, body.len() as u64, &mut Transfer { cancelled: &|| false, progress: &mut |_, _, _| {}, log: &|_| {} }).is_err());
        let res = download_inner(&url, &dest, body.len() as u64, &mut Transfer {
            cancelled: &|| false,
            progress: &mut |d, _, _| seen = d,
            log: &|l| logs.borrow_mut().push(l.to_string()),
        });
        res.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body);
        assert_eq!(seen, body.len() as u64);
        assert!(logs.borrow().iter().any(|l| l.starts_with("Resuming")), "{:?}", logs.borrow());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_single_top_folder() {
        let dir = std::env::temp_dir().join(format!("zip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let src = dir.join("src").join("CNBetaWin3.5.0");
        std::fs::create_dir_all(src.join("ZenlessZoneZeroBeta_Data")).unwrap();
        std::fs::write(src.join("ZenlessZoneZeroBeta.exe"), b"exe").unwrap();
        std::fs::write(src.join("ZenlessZoneZeroBeta_Data").join("a.dat"), vec![5u8; 100_000]).unwrap();
        let zip = dir.join("c.zip");
        let ok = std::process::Command::new("tar.exe")
            .args(["-a", "-c", "-f"])
            .arg(&zip)
            .arg("-C")
            .arg(dir.join("src"))
            .arg("CNBetaWin3.5.0")
            .status()
            .unwrap();
        assert!(ok.success());
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let game = extract(&zip, &out, "CNBetaWin3.5.0", &mut Transfer { cancelled: &|| false, progress: &mut |_, _, _| {}, log: &|_| {} }).unwrap();
        assert_eq!(game, out.join("CNBetaWin3.5.0"));
        assert!(game.join("ZenlessZoneZeroBeta.exe").is_file());
        assert_eq!(std::fs::read(game.join("ZenlessZoneZeroBeta_Data").join("a.dat")).unwrap().len(), 100_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn tar_zst(path: &Path, files: &[(&str, &[u8])]) {
        let mut b = tar::Builder::new(Vec::new());
        for (name, data) in files {
            let mut h = tar::Header::new_gnu();
            // Written straight into the header: the builder itself refuses unsafe paths.
            h.as_old_mut().name[..name.len()].copy_from_slice(name.as_bytes());
            h.set_size(data.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(if name.ends_with('/') { tar::EntryType::Directory } else { tar::EntryType::Regular });
            h.set_cksum();
            b.append(&h, *data).unwrap();
        }
        std::fs::write(path, zstd::encode_all(&b.into_inner().unwrap()[..], 3).unwrap()).unwrap();
    }

    #[test]
    fn extracts_tar_zst() {
        let dir = std::env::temp_dir().join(format!("tzst-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Data zstd can't shrink, so cutting the archive short really loses some of it.
        let mut x = 1u32;
        let big: Vec<u8> = (0..3_000_000).map(|_| { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x as u8 }).collect();
        let a = dir.join("c.tar.zst");
        let run = |name: &str| {
            let out = dir.join(name);
            std::fs::create_dir_all(&out).unwrap();
            let mut seen = (0, 0);
            let r = extract(&a, &out, "CNBetaWin3.5.3", &mut Transfer { cancelled: &|| false, progress: &mut |d, t, _| seen = (d, t), log: &|_| {} });
            (r, out, seen)
        };

        // The real 3.5.3 layout: no top folder, every path starting with "./".
        tar_zst(&a, &[("./", b""), ("./version_info", b"CNBetaWin3.5.3"), ("./ZenlessZoneZeroBeta_Data/", b""), ("./ZenlessZoneZeroBeta_Data/a.blk", &big)]);
        let (game, out, seen) = run("flat");
        let game = game.unwrap();
        assert_eq!(game, out.join("CNBetaWin3.5.3"));
        assert_eq!(std::fs::read(game.join("version_info")).unwrap(), b"CNBetaWin3.5.3");
        assert_eq!(std::fs::read(game.join("ZenlessZoneZeroBeta_Data").join("a.blk")).unwrap(), big);
        assert!(seen.0 == seen.1 && seen.1 > 0);

        // Cut short: an error, never a "finished" game.
        let whole = std::fs::read(&a).unwrap();
        std::fs::write(&a, &whole[..whole.len() / 2]).unwrap();
        assert!(run("cut").0.unwrap_err().contains("damaged"));

        // Wrapped in the expected folder, or in some other one.
        tar_zst(&a, &[("CNBetaWin3.5.3/version_info", b"x")]);
        let (game, out, _) = run("wrapped");
        assert_eq!(game.unwrap(), out.join("CNBetaWin3.5.3"));
        tar_zst(&a, &[("Client/version_info", b"x")]);
        let (game, out, _) = run("other");
        assert_eq!(game.unwrap(), out.join("CNBetaWin3.5.3").join("Client"));

        for bad in ["../evil.txt", "a/../../evil.txt", "C:/evil.txt", "/evil.txt"] {
            tar_zst(&a, &[(bad, b"x")]);
            assert!(run("bad").0.unwrap_err().contains("unsafe path"), "{bad}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn full_zst_replaces_the_zip() {
        let full = |url: &str| format!(r#"{{"version":"3.5.3","url":"{url}","size":1,"folder":"f"}}"#);
        let json = format!(r#"{{"games":{{"g":{{"versionFile":"v","current":"3.5.3","full":{},"fullZst":{}}}}}}}"#, full("https://a/c.zip"), full("https://a/c.tar.zst"));
        let idx = parse_index(&json).unwrap();
        assert_eq!(idx.games["g"].full.as_ref().unwrap().url, "https://a/c.tar.zst");
    }

    /// Unpacks a real client archive: set TZST to a `.tar.zst` and TZST_OUT to an empty folder.
    #[test]
    #[ignore]
    fn extracts_a_real_tar_zst() {
        let (a, out) = (std::env::var("TZST").unwrap(), std::env::var("TZST_OUT").unwrap());
        let start = Instant::now();
        let r = extract(Path::new(&a), Path::new(&out), "CNBetaWin3.5.3", &mut Transfer { cancelled: &|| false, progress: &mut |_, _, _| {}, log: &|_| {} });
        println!("{r:?} in {:.1}s", start.elapsed().as_secs_f64());
    }

    /// The bundled Zift applies a delta to a folder with a read-only file once the
    /// attribute is cleared, and the version file moves to the target version.
    #[test]
    #[cfg(windows)]
    fn bundled_zift_applies_after_clearing_read_only() {
        let dir = std::env::temp_dir().join(format!("zift-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (src, tgt, app) = (dir.join("src"), dir.join("tgt"), dir.join("app"));
        for d in [&src, &tgt, &app] {
            std::fs::create_dir_all(d).unwrap();
        }
        let blob: Vec<u8> = (0..400_000u32).map(|i| (i * 13 % 241) as u8).collect();
        for d in [&src, &app] {
            std::fs::write(d.join("version_info"), "CNBetaWin3.4.5").unwrap();
            std::fs::write(d.join("data.bin"), &blob).unwrap();
        }
        std::fs::write(tgt.join("version_info"), "CNBetaWin3.5.0").unwrap();
        let mut changed = blob.clone();
        changed.extend_from_slice(b"new");
        std::fs::write(tgt.join("data.bin"), &changed).unwrap();
        let mut p = std::fs::metadata(app.join("data.bin")).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(app.join("data.bin"), p).unwrap();

        let zift = zift_exe(&dir.join("tools")).unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        let delta = dir.join("d.ziff");
        let mut c = crate::procs::command(&zift.display().to_string(), &path);
        c.arg(&src).arg(&tgt).arg(&delta).args(["-a", "-y", "--integration", "n", "--source-version", "CNBetaWin3.4.5", "--target-version", "CNBetaWin3.5.0"]);
        assert_eq!(crate::procs::stream(c, |_| {}).unwrap().code, 0);

        assert_eq!(clear_read_only(&app).unwrap(), 1);
        // As the launcher runs it: in a pseudo-console, reading the drawn progress bar.
        let mut top = 0.0;
        let args = [delta.as_os_str(), app.as_os_str(), std::ffi::OsStr::new("-a"), std::ffi::OsStr::new("-y")];
        let (code, screen) = crate::conpty::run(&zift, &args, &app, |lines| {
            if let Some(("apply", pct)) = lines.iter().rev().find_map(|l| zift_percent(l.trim_start())) {
                top = pct;
            }
        })
        .unwrap();
        assert_eq!(code, 0, "{screen:?}");
        assert_eq!(top, 100.0, "{screen:?}");
        assert!(screen.iter().any(|l| l.contains("Complete!")), "{screen:?}");
        assert_eq!(std::fs::read(app.join("data.bin")).unwrap(), changed);
        let gi = gi();
        assert_eq!(installed_version(&gi, &app).as_deref(), Some("3.5.0"));
        assert_eq!(zift_result(code, &screen), ZiftResult::Applied);
        // Zift leaves its working folder behind; the launcher removes it.
        assert!(zift_work(&app).exists());
        assert!(remove_zift_work(&app).unwrap());
        assert!(!zift_work(&app).exists());
        assert!(!remove_zift_work(&app).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Real Zift runs on a folder without the crash reporter (fine) and without a game file (not fine).
    #[test]
    #[cfg(windows)]
    fn missing_crash_reporter_is_not_a_failed_update() {
        let dir = std::env::temp_dir().join(format!("zift-reporter-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let blob: Vec<u8> = (0..400_000u32).map(|i| (i * 13 % 241) as u8).collect();
        let client = |name: &str, version: &str, reporter: &str| {
            let d = dir.join(name);
            std::fs::create_dir_all(&d).unwrap();
            let with = |tail: &str| [blob.as_slice(), tail.as_bytes()].concat();
            std::fs::write(d.join("version_info"), format!("CNBetaWin{version}")).unwrap();
            std::fs::write(d.join("data.blk"), with(version)).unwrap();
            std::fs::write(d.join(CRASH_REPORTER), with(reporter)).unwrap();
            d
        };
        let zift = zift_exe(&dir.join("tools")).unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        // The reporter can be changed by the update or the same in both versions.
        for reporter in ["3.5.3", "3.5.2"] {
            let (old, new) = (client("old", "3.5.2", "3.5.2"), client("new", "3.5.3", reporter));
            let delta = dir.join(format!("{reporter}.ziff"));
            let mut c = crate::procs::command(&zift.display().to_string(), &path);
            c.arg(&old).arg(&new).arg(&delta).args(["-a", "-y", "--integration", "n", "--source-version", "3.5.2", "--target-version", "3.5.3"]);
            assert_eq!(crate::procs::stream(c, |_| {}).unwrap().code, 0);
            let apply = |missing: &[&str]| {
                let _ = std::fs::remove_dir_all(dir.join("game"));
                let game = client("game", "3.5.2", "3.5.2");
                for f in missing {
                    std::fs::remove_file(game.join(f)).unwrap();
                }
                let args = [delta.as_os_str(), game.as_os_str(), std::ffi::OsStr::new("-a"), std::ffi::OsStr::new("-y")];
                let (code, screen) = crate::conpty::run(&zift, &args, &game, |_| {}).unwrap();
                (zift_result(code, &screen), game, screen)
            };
            assert_eq!(apply(&[]).0, ZiftResult::Applied);
            let (r, game, screen) = apply(&[CRASH_REPORTER]);
            assert_eq!(r, ZiftResult::NoCrashReporter, "{screen:?}");
            for f in ["version_info", "data.blk"] {
                assert!(std::fs::read(game.join(f)).unwrap() == std::fs::read(new.join(f)).unwrap(), "{f} wasn't updated");
            }
            // A missing game file still fails, and is the one named.
            for missing in [&["data.blk"][..], &["data.blk", CRASH_REPORTER]] {
                let (r, _, screen) = apply(missing);
                assert!(matches!(&r, ZiftResult::Failed(Some(e)) if e.contains("data.blk")), "{r:?} {screen:?}");
            }
        }
        // Stopped before the end: never treated as updated.
        let early = ["Error: Checking source: UnityCrashHandler64.exe (MissingRequiredSource)".to_string()];
        assert!(matches!(zift_result(1, &early), ZiftResult::Failed(Some(_))));
        assert_eq!(zift_result(1, &[]), ZiftResult::Failed(None));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clears_read_only() {
        let dir = std::env::temp_dir().join(format!("ro-test-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let f = dir.join("sub").join("a.bin");
        std::fs::write(&f, b"x").unwrap();
        let mut p = std::fs::metadata(&f).unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&f, p).unwrap();
        assert_eq!(clear_read_only(&dir).unwrap(), 1);
        assert!(!std::fs::metadata(&f).unwrap().permissions().readonly());
        assert_eq!(clear_read_only(&dir).unwrap(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
