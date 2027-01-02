//! The slim game client (beta): a game folder that keeps only what the production game lacks
//! and reads the rest from the player's production install while the game runs.
//!
//! The server checkout owns the format. Its `scripts\direct_client.py` makes, updates and
//! repairs such a folder, so this module only runs that tool, reads its progress, and looks
//! after the folders around it. The tool also reads `.ziff` patches. Zift itself must never
//! run on a slim folder: it would read the placeholder files as zeros.

use crate::{clients, procs};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

const TOOL: &str = "scripts/direct_client.py";
/// The release the checkout expects; the one in `runtime` (git-ignored) wins, for testing
/// files that aren't published yet.
const RELEASES: [&str; 2] = ["runtime/direct-release.json", "scripts/direct-release.json"];
const STATE: &str = ".slim-install.json";
const MAP: &str = "direct.map";
const PRODUCTION_EXE: &str = "ZenlessZoneZero.exe";
const BETA_EXE: &str = "ZenlessZoneZeroBeta.exe";
const PERSISTENT: &str = "ZenlessZoneZeroBeta_Data/Persistent";
const FOLDER_NAME: &str = "ZZZ slim client";

// ───────────────────────────── folders ─────────────────────────────

#[derive(Deserialize, Default)]
struct State {
    #[serde(default)]
    direct: bool,
}

/// Whether the tool made this folder (also when an interrupted update left it unfinished).
pub fn is_slim(client: &Path) -> bool {
    let state = std::fs::read_to_string(client.join(STATE)).ok().and_then(|s| serde_json::from_str::<State>(&s).ok());
    state.is_some_and(|s| s.direct) || client.join(MAP).is_file()
}

fn has_game(dir: &Path) -> bool {
    dir.join(PRODUCTION_EXE).is_file() && dir.join("ZenlessZoneZero_Data/StreamingAssets/Blocks").is_dir()
}

/// The production game folder for what the player picked: that folder, or the game folder
/// inside it (the official launcher puts the game in a subfolder of its own, Steam in one
/// under `games`).
pub fn find_production(picked: &Path) -> Result<PathBuf, String> {
    if has_game(picked) {
        return Ok(picked.to_path_buf());
    }
    if picked.join(BETA_EXE).is_file() {
        return Err("That's the beta client. Choose the folder of your normal Zenless Zone Zero install.".into());
    }
    let inside: Vec<PathBuf> = [picked.to_path_buf(), picked.join("games")]
        .iter()
        .flat_map(|d| std::fs::read_dir(d).into_iter().flatten().flatten())
        .map(|e| e.path())
        .filter(|p| has_game(p))
        .collect();
    match inside.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!("{PRODUCTION_EXE} and its game files weren't found in that folder. Choose the folder of your normal Zenless Zone Zero install.")),
        _ => Err("There's more than one game in that folder. Choose the game folder itself.".into()),
    }
}

fn norm(p: &Path) -> String {
    let full = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let text = full.display().to_string().replace('\\', "/");
    text.trim_start_matches("//?/").trim_end_matches('/').to_lowercase()
}

pub fn same(a: &Path, b: &Path) -> bool {
    norm(a) == norm(b)
}

/// One folder is the other, or is inside it.
pub fn overlaps(a: &Path, b: &Path) -> bool {
    let (a, b) = (norm(a), norm(b));
    a == b || a.starts_with(&format!("{b}/")) || b.starts_with(&format!("{a}/"))
}

/// Where a new slim client goes unless the player picks a folder: next to the current one.
/// A slim folder that's already there is used again, so an interrupted run continues.
pub fn suggested(beside: &Path) -> PathBuf {
    let free = |p: &Path| match std::fs::read_dir(p) {
        Ok(mut d) => d.next().is_none() || is_slim(p),
        Err(_) => !p.exists(),
    };
    let names = std::iter::once(FOLDER_NAME.to_string()).chain((2..100).map(|n| format!("{FOLDER_NAME} {n}")));
    names.map(|n| beside.join(n)).find(|p| free(p)).unwrap_or_else(|| beside.join(FOLDER_NAME))
}

/// Copies the in-game settings from the old folder, unless the slim folder has newer ones.
pub fn carry_settings(from: &Path, to: &Path) -> Result<usize, String> {
    let mut files = vec![PathBuf::from("restart-speed.txt")];
    let storage = Path::new(PERSISTENT).join("LocalStorage");
    if let Ok(entries) = std::fs::read_dir(from.join(&storage)) {
        files.extend(entries.flatten().filter(|e| e.path().is_file()).map(|e| storage.join(e.file_name())));
    }
    let time = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    let mut copied = 0;
    for f in files {
        let (a, b) = (from.join(&f), to.join(&f));
        let Some(have) = time(&a) else { continue };
        if time(&b).is_some_and(|t| t >= have) {
            continue;
        }
        std::fs::create_dir_all(b.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::copy(&a, &b).map_err(|e| format!("Can't copy {}: {e}", f.display()))?;
        copied += 1;
    }
    Ok(copied)
}

// ───────────────────────────── status ─────────────────────────────

#[derive(Serialize, Clone, Default, Debug)]
pub struct SlimStatus {
    /// The setting. Off until the player turns it on.
    pub enabled: bool,
    pub production: Option<String>,
    /// Why the production folder can't be used, or None.
    pub production_problem: Option<String>,
    /// The chosen game folder is a slim one.
    pub active: bool,
    /// Why a slim client can't be made right now, or None.
    pub unavailable: Option<String>,
    pub suggested: String,
    /// The full client used before slimming, while it's still on disk.
    pub full_client: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    client: String,
    index: String,
    engine_pack: String,
}

fn release(checkout: &Path) -> Option<Release> {
    RELEASES.iter().find_map(|r| std::fs::read_to_string(checkout.join(r)).ok()).and_then(|s| serde_json::from_str(&s).ok())
}

/// Why this checkout can't run a slim client at all, or None.
pub fn unsupported(checkout: &Path) -> Option<String> {
    if !checkout.is_dir() {
        return Some("Install the server first.".into());
    }
    (!checkout.join(TOOL).is_file()).then(|| "This server version doesn't support the slim client. Update the server, or switch to the Main branch.".into())
}

fn unavailable(checkout: &Path) -> Option<String> {
    unsupported(checkout).or_else(|| match release(checkout) {
        Some(r) if !r.index.is_empty() && !r.engine_pack.is_empty() => None,
        _ => Some("The slim client isn't available for this version yet.".into()),
    })
}

/// The settings as saved; `status` adds what's on disk.
#[derive(Default, Clone)]
pub struct Saved {
    pub enabled: bool,
    pub production: Option<String>,
    pub full_client: Option<String>,
}

pub fn status(saved: Saved, checkout: &Path, client: Option<&Path>, install_root: &Path) -> SlimStatus {
    let active = client.is_some_and(is_slim);
    SlimStatus {
        enabled: saved.enabled,
        production_problem: saved.production.as_deref().and_then(|p| match has_game(Path::new(p)) {
            true => None,
            false => Some("The production game isn't in this folder any more. Choose it again.".into()),
        }),
        production: saved.production,
        active,
        unavailable: unavailable(checkout),
        suggested: suggested(client.and_then(Path::parent).unwrap_or(install_root)).display().to_string(),
        full_client: saved.full_client.filter(|f| active && Path::new(f).join(BETA_EXE).is_file() && !client.is_some_and(|c| same(c, Path::new(f)))),
    }
}

/// A slim client takes the same patches as a full one. Where the download index has none, the
/// tool can still bring it to the release the checkout publishes, when the player presses Play.
pub fn assess(gi: &clients::GameIndex, checkout: &Path, client: &Path) -> clients::ClientUpdate {
    let usual = clients::assess(gi, Some(client));
    if matches!(usual.state, "patch" | "current" | "newer") {
        return usual;
    }
    let version = usual.version;
    let required = release(checkout)
        .map(|r| r.client.strip_prefix(gi.version_prefix.as_str()).unwrap_or(&r.client).to_string())
        .unwrap_or_else(|| gi.current.clone());
    clients::ClientUpdate {
        state: if version.as_deref() == Some(required.as_str()) { "current" } else { "slim" },
        version,
        required,
        steps: Vec::new(),
        patch_bytes: 0,
        full_version: gi.full.as_ref().map(|f| f.version.clone()),
        full_bytes: gi.full.as_ref().map(|f| f.size),
        downloaded: false,
        preload: None,
    }
}

// ───────────────────────────── the tool ─────────────────────────────

/// What the tool is doing, ready to show.
#[derive(Debug, PartialEq)]
pub struct Step {
    pub phase: &'static str,
    pub message: &'static str,
    pub percent: Option<f64>,
    pub detail: String,
}

/// Reads one progress line; None for the other events and for plain text.
pub fn step(event: &Value) -> Option<Step> {
    if event["event"] != "progress" {
        return None;
    }
    let number = |k: &str| event[k].as_u64();
    let (phase, message) = match event["stage"].as_str()? {
        "scan" => ("client-slim-scan", "Reading your production game"),
        "own-files" => ("client-slim-check", "Checking the slim client"),
        "seed" => ("client-slim-seed", "Reading your current client"),
        "patch" => ("client-slim-patch", "Applying the update"),
        "build" => ("client-slim-build", "Putting the slim client together"),
        "switch" => ("client-slim-switch", "Finishing the slim client"),
        _ => return None,
    };
    let (percent, mut detail) = match (number("files"), number("of")) {
        (Some(n), Some(of)) if of > 0 => (Some(n as f64 * 100.0 / of as f64), format!("{n} / {of} files")),
        _ => (None, String::new()),
    };
    if let Some(b) = number("downloaded").filter(|b| *b > 0) {
        detail.push_str(&format!(" · {} downloaded", clients::gib(b)));
    }
    Some(Step { phase, message, percent, detail })
}

/// What to tell the player when the tool stopped, from its `error` event.
fn explain(event: &Value) -> String {
    let said = event["message"].as_str().unwrap_or("The slim client tool stopped without a reason. Open the log for details.");
    match event["code"].as_str() {
        Some("production-missing") => "Your production game wasn't found. Choose its folder again under Settings → Slim game client.".into(),
        Some("incomplete") => format!("Some files couldn't be downloaded. Your game folder wasn't changed; trying again continues where it stopped. ({said})"),
        _ => said.into(),
    }
}

/// Runs `direct_client.py update` on `client` and returns its closing event.
pub fn run(
    checkout: &Path,
    client: &Path,
    production: &Path,
    extra: &[OsString],
    path_env: &str,
    cancelled: &dyn Fn() -> bool,
    on_line: &mut dyn FnMut(&str, Option<Step>),
) -> Result<Value, String> {
    if let Some(why) = unsupported(checkout) {
        return Err(why);
    }
    let mut cmd = procs::command("python", path_env);
    cmd.current_dir(checkout).arg("-B").arg(checkout.join(TOOL)).arg("update").arg("--json");
    cmd.arg("--client").arg(client).arg("--production").arg(production).args(extra);
    let mut last = Value::Null;
    let mut text = String::new();
    let out = procs::stream_until(cmd, cancelled, |line| match serde_json::from_str::<Value>(line) {
        Ok(v) if v.is_object() => {
            let step = step(&v);
            if step.is_none() {
                on_line(v["message"].as_str().unwrap_or(line), None);
            } else {
                on_line("", step);
            }
            last = v;
        }
        _ => {
            on_line(line, None);
            text = line.to_string();
        }
    })?;
    if cancelled() {
        return Err("Cancelled. Finished downloads are kept, so starting again takes less time.".into());
    }
    match (out.code, last["event"].as_str()) {
        (0, Some("done")) => Ok(last),
        (_, Some("error")) => Err(explain(&last)),
        _ => Err(format!("The slim client tool stopped unexpectedly{}", if text.is_empty() { ".".into() } else { format!(": {text}") })),
    }
}

// ─────────────────────── removing the full client ───────────────────────

#[derive(Default, Debug, PartialEq)]
pub struct Removed {
    pub files: usize,
    pub bytes: u64,
    /// Files of the player's own that stayed, so the folder is still there.
    pub kept: bool,
}

/// A relative path from a game list that can't lead out of the folder.
fn safe_name(name: &str) -> Option<PathBuf> {
    let p = PathBuf::from(name.replace('\\', "/"));
    let plain = !name.is_empty() && !name.contains(':') && p.components().all(|c| matches!(c, Component::Normal(_)));
    plain.then_some(p)
}

/// The game's own files in a full client: everything on its official lists, and what the game
/// downloaded into `Persistent`. Anything else (combat logs, mods, backups) isn't listed.
pub fn official_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut names = Vec::new();
    let entries = std::fs::read_dir(root).map_err(|e| format!("Can't read {}: {e}", root.display()))?;
    let lists: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with("pkg_version"))).collect();
    if !lists.iter().any(|p| p.file_name().is_some_and(|n| n == "pkg_version")) {
        return Err(format!("{} has no list of its game files (pkg_version), so the launcher can't tell which files to delete. Delete the folder yourself if you no longer need it.", root.display()));
    }
    for list in lists {
        let text = std::fs::read_to_string(&list).map_err(|e| format!("Can't read {}: {e}", list.display()))?;
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            let name = serde_json::from_str::<Value>(line).ok().and_then(|v| v["remoteName"].as_str().and_then(safe_name));
            names.push(name.ok_or_else(|| format!("{} is damaged. Nothing was deleted.", list.display()))?);
        }
        names.push(PathBuf::from(list.file_name().unwrap()));
    }
    let mut stack: Vec<PathBuf> = ["Blocks", "Bundles", "Audio", "Video"].iter().map(|d| Path::new(PERSISTENT).join(d)).collect();
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(root.join(&dir)).into_iter().flatten().flatten() {
            match e.file_type() {
                Ok(t) if t.is_symlink() => {} // never follow links out of the folder
                Ok(t) if t.is_dir() => stack.push(dir.join(e.file_name())),
                Ok(_) => names.push(dir.join(e.file_name())),
                Err(_) => {}
            }
        }
    }
    let mut seen = HashSet::new();
    names.retain(|n| seen.insert(n.to_string_lossy().to_lowercase()));
    Ok(names)
}

/// Deletes the game's own files from a full client and leaves everything else.
pub fn remove_full(root: &Path, cancelled: &dyn Fn() -> bool, progress: &mut dyn FnMut(usize, usize, u64)) -> Result<Removed, String> {
    let names = official_files(root)?;
    let real_root = norm(root);
    // A folder inside may be a link to somewhere else, such as the production game.
    let mut inside: HashMap<PathBuf, bool> = HashMap::new();
    let mut done = Removed::default();
    let mut folders = HashSet::new();
    for (i, name) in names.iter().enumerate() {
        if cancelled() {
            return Err(format!("Stopped after deleting {} files ({}).", done.files, clients::gib(done.bytes)));
        }
        let path = root.join(name);
        let parent = path.parent().unwrap().to_path_buf();
        let ok = *inside.entry(parent.clone()).or_insert_with(|| {
            let here = name.parent().unwrap().display().to_string().to_lowercase();
            norm(&parent) == format!("{real_root}/{here}").trim_end_matches('/')
        });
        let Ok(meta) = std::fs::symlink_metadata(&path) else { continue };
        if !ok || !meta.is_file() {
            continue;
        }
        let mut permissions = meta.permissions();
        if permissions.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(false);
            let _ = std::fs::set_permissions(&path, permissions);
        }
        std::fs::remove_file(&path).map_err(|e| format!("Can't delete {}: {e}. {} files were deleted before it.", path.display(), done.files))?;
        done.files += 1;
        done.bytes += meta.len();
        let mut folder = name.parent();
        while let Some(f) = folder {
            folders.insert(f.to_path_buf());
            folder = f.parent();
        }
        progress(i + 1, names.len(), done.bytes);
    }
    // Folders that are empty now, deepest first; remove_dir never removes one with files in it.
    let mut folders: Vec<PathBuf> = folders.into_iter().collect();
    folders.sort_by_key(|f| std::cmp::Reverse(f.components().count()));
    for f in folders {
        let _ = std::fs::remove_dir(root.join(f));
    }
    done.kept = root.exists();
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Dir(PathBuf);
    impl Dir {
        fn new(name: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("kl-slim-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Dir(d)
        }
        fn put(&self, name: &str, body: &str) -> PathBuf {
            let p = self.0.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, body).unwrap();
            p
        }
    }
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn production_folder_is_checked() {
        let d = Dir::new("production");
        d.put("Program/ZenlessZoneZero Game/ZenlessZoneZero.exe", "");
        d.put("Program/ZenlessZoneZero Game/ZenlessZoneZero_Data/StreamingAssets/Blocks/1.blk", "");
        d.put("Program/logs/a.txt", "");
        d.put("beta/ZenlessZoneZeroBeta.exe", "");
        d.put("half/ZenlessZoneZero.exe", "");
        let game = d.0.join("Program/ZenlessZoneZero Game");
        assert_eq!(find_production(&game).unwrap(), game);
        assert!(same(&find_production(&d.0.join("Program")).unwrap(), &game));
        d.put("Steam/games/ZenlessZoneZero Game/ZenlessZoneZero.exe", "");
        d.put("Steam/games/ZenlessZoneZero Game/ZenlessZoneZero_Data/StreamingAssets/Blocks/1.blk", "");
        assert!(same(&find_production(&d.0.join("Steam")).unwrap(), &d.0.join("Steam/games/ZenlessZoneZero Game")));
        assert!(find_production(&d.0.join("beta")).unwrap_err().contains("beta client"));
        assert!(find_production(&d.0.join("half")).is_err(), "an unfinished install has no game files");
        assert!(find_production(&d.0.join("nowhere")).is_err());
    }

    #[test]
    fn slim_folders_are_recognised() {
        let d = Dir::new("state");
        d.put("full/ZenlessZoneZeroBeta.exe", "");
        d.put("slim/.slim-install.json", r#"{"client": "CNBetaWin3.5.3", "direct": true, "complete": false}"#);
        d.put("copy/.slim-install.json", r#"{"type": "slim", "complete": true}"#);
        d.put("damaged/direct.map", "x");
        let slim = |n: &str| is_slim(&d.0.join(n));
        assert_eq!((slim("full"), slim("slim"), slim("copy"), slim("damaged"), slim("nowhere")), (false, true, false, true, false));
    }

    #[test]
    fn suggests_a_free_folder_and_continues_an_unfinished_one() {
        let d = Dir::new("suggest");
        assert_eq!(suggested(&d.0), d.0.join("ZZZ slim client"));
        d.put("ZZZ slim client/photo.png", "mine");
        assert_eq!(suggested(&d.0), d.0.join("ZZZ slim client 2"));
        d.put("ZZZ slim client 2/.slim-install.json", r#"{"direct": true, "complete": false}"#);
        assert_eq!(suggested(&d.0), d.0.join("ZZZ slim client 2"));
    }

    #[test]
    fn folders_must_stay_apart() {
        let d = Dir::new("overlap");
        let a = d.put("Game/a.txt", "").parent().unwrap().to_path_buf();
        assert!(overlaps(&a, &a.join("slim")) && overlaps(&a.join("slim"), &a) && overlaps(&a, &a));
        assert!(!overlaps(&a, &d.0.join("Game 2")), "a longer name isn't inside");
        assert!(same(&a, Path::new(&a.display().to_string().to_uppercase())));
    }

    #[test]
    fn newer_settings_win() {
        let d = Dir::new("settings");
        let storage = format!("{PERSISTENT}/LocalStorage");
        d.put(&format!("slim/{storage}/USD_667.bin"), "slim, older");
        std::thread::sleep(std::time::Duration::from_millis(30));
        d.put(&format!("full/{storage}/USD_667.bin"), "full, newer");
        d.put(&format!("full/{storage}/USD_0.bin"), "full, older");
        d.put("full/restart-speed.txt", "2");
        std::thread::sleep(std::time::Duration::from_millis(30));
        d.put(&format!("slim/{storage}/USD_0.bin"), "slim, newer");
        let (full, slim) = (d.0.join("full"), d.0.join("slim"));
        assert_eq!(carry_settings(&full, &slim).unwrap(), 2);
        let read = |n: &str| std::fs::read_to_string(slim.join(n)).unwrap();
        assert_eq!(read(&format!("{storage}/USD_667.bin")), "full, newer");
        assert_eq!(read(&format!("{storage}/USD_0.bin")), "slim, newer");
        assert_eq!(read("restart-speed.txt"), "2");
        assert_eq!(carry_settings(&full, &slim).unwrap(), 0, "nothing left to copy");
        assert_eq!(carry_settings(&d.0.join("nowhere"), &slim).unwrap(), 0);
    }

    #[test]
    fn status_follows_the_folders() {
        let d = Dir::new("status");
        let checkout = d.0.join("server");
        let full = d.put("full/ZenlessZoneZeroBeta.exe", "").parent().unwrap().to_path_buf();
        let slim = d.put("slim/.slim-install.json", r#"{"direct": true}"#).parent().unwrap().to_path_buf();
        let text = |p: &Path| p.display().to_string();
        let saved = Saved { enabled: true, production: Some(text(&d.0.join("gone"))), full_client: Some(text(&full)) };

        let off = status(Saved::default(), &checkout, Some(&full), &d.0);
        assert!(!off.enabled && !off.active && off.production.is_none() && off.production_problem.is_none());
        assert_eq!(off.unavailable.as_deref(), Some("Install the server first."));

        std::fs::create_dir_all(&checkout).unwrap();
        assert!(status(saved.clone(), &checkout, Some(&full), &d.0).unavailable.unwrap().contains("doesn't support"));
        d.put("server/scripts/direct_client.py", "");
        d.put("server/scripts/direct-release.json", r#"{"client": "CNBetaWin3.5.3", "index": "", "engine_pack": ""}"#);
        assert!(status(saved.clone(), &checkout, Some(&full), &d.0).unavailable.unwrap().contains("isn't available"));
        d.put("server/runtime/direct-release.json", r#"{"client": "CNBetaWin3.5.3", "index": "a", "engine_pack": "b"}"#);
        let s = status(saved.clone(), &checkout, Some(&full), &d.0);
        assert!(s.unavailable.is_none() && s.production_problem.is_some() && s.full_client.is_none(), "{s:?}");
        let s = status(saved.clone(), &checkout, Some(&slim), &d.0);
        assert!(s.active && s.full_client == Some(text(&full)), "{s:?}");
        std::fs::remove_dir_all(&full).unwrap();
        assert!(status(saved, &checkout, Some(&slim), &d.0).full_client.is_none());
    }

    #[test]
    fn slim_clients_are_offered_the_same_patches() {
        let d = Dir::new("assess");
        let patch = |from: &str, to: &str| json!({"from": from, "to": to, "url": format!("https://example.invalid/{from}.ziff"), "size": 100});
        let gi = |current: &str, preload: Option<&str>| -> clients::GameIndex {
            serde_json::from_value(json!({"versionFile": "version_info", "versionPrefix": "CNBetaWin", "current": current, "preload": preload,
                "patches": [patch("3.5.3", "3.5.4"), patch("3.5.4", "3.5.5")]})).unwrap()
        };
        let checkout = d.0.join("server");
        d.put("server/scripts/direct-release.json", r#"{"client": "CNBetaWin3.5.3", "index": "a", "engine_pack": "b"}"#);
        let client = d.put("slim/version_info", "CNBetaWin3.5.3").parent().unwrap().to_path_buf();
        let look = |gi: &clients::GameIndex| { let u = assess(gi, &checkout, &client); (u.state, u.required, u.patch_bytes, u.preload.is_some()) };
        assert_eq!(look(&gi("3.5.3", None)), ("current", "3.5.3".into(), 0, false));
        assert_eq!(look(&gi("3.5.3", Some("3.5.4"))), ("current", "3.5.3".into(), 0, true));
        assert_eq!(look(&gi("3.5.5", None)), ("patch", "3.5.5".into(), 200, false));
        d.put("slim/version_info", "CNBetaWin3.5.5"); // past the published release
        assert_eq!(look(&gi("3.5.5", None)).0, "current");
        d.put("slim/version_info", "CNBetaWin3.5.2"); // no patch, but the published release helps
        assert_eq!(look(&gi("3.5.3", None)), ("slim", "3.5.3".into(), 0, false));
    }

    #[test]
    fn progress_lines_are_understood() {
        let s = step(&json!({"event": "progress", "stage": "build", "files": 50, "of": 200, "downloaded": 1u64 << 30})).unwrap();
        assert_eq!((s.phase, s.percent, s.detail.as_str()), ("client-slim-build", Some(25.0), "50 / 200 files · 1.00 GiB downloaded"));
        let s = step(&json!({"event": "progress", "stage": "own-files"})).unwrap();
        assert_eq!((s.percent, s.detail.as_str()), (None, ""));
        assert_eq!(step(&json!({"event": "progress", "stage": "plan", "files": 9})), None);
        assert_eq!(step(&json!({"event": "done"})), None);
    }

    /// Runs a stand-in for the tool, so the launcher's side of the conversation is checked.
    #[test]
    fn runs_the_tool_and_explains_errors() {
        let d = Dir::new("tool");
        let path = procs::fresh_path(&[]);
        let run_with = |body: &str, stop: bool| {
            d.put("server/scripts/direct_client.py", &format!("import json, sys, time\nsay = lambda **v: print(json.dumps(v), flush=True)\n{body}\n"));
            let mut seen = Vec::new();
            let extra = [OsString::from("--seed"), OsString::from(r"C:\old client")];
            let r = run(&d.0.join("server"), &d.0.join("slim é"), &d.0.join("prod"), &extra, &path, &|| stop, &mut |l, s| seen.push(s.map(|s| s.phase.to_string()).unwrap_or(l.to_string())));
            (r, seen)
        };
        let (r, seen) = run_with("say(event='progress', stage='scan', files=1, of=2)\nprint('odd text')\nsay(event='done', message='ok', args=sys.argv[1:])", false);
        let done = r.unwrap();
        assert_eq!(seen, ["client-slim-scan", "odd text", "ok"]);
        let args: Vec<&str> = done["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
        assert_eq!((args[0], args[1], args[6], args[7]), ("update", "--json", "--seed", r"C:\old client"));
        assert!(args[3].ends_with("slim é"), "{args:?}");

        let error = |body: &str| run_with(body, false).0.unwrap_err();
        assert!(error("say(event='error', code='production-missing', message='x')\nsys.exit(3)").contains("Settings"));
        assert_eq!(error("say(event='error', code='no-space', message='9.4 GiB of free space is needed')\nsys.exit(2)"), "9.4 GiB of free space is needed");
        assert!(error("say(event='progress', stage='scan')\nraise ValueError('boom')").contains("boom"));
        let started = std::time::Instant::now();
        assert!(run_with("time.sleep(30)", true).0.unwrap_err().starts_with("Cancelled"));
        assert!(started.elapsed().as_secs() < 15);
    }

    #[test]
    fn removing_the_full_client_keeps_the_players_files() {
        let d = Dir::new("remove");
        let root = d.0.join("full");
        d.put("full/ZenlessZoneZeroBeta_Data/StreamingAssets/Blocks/1.blk", "12345");
        let locked = d.put("full/GameAssembly.dll", "123");
        let mut p = locked.metadata().unwrap().permissions();
        p.set_readonly(true);
        std::fs::set_permissions(&locked, p).unwrap();
        d.put(&format!("full/{PERSISTENT}/Blocks/hotfix.blk"), "1234567");
        d.put(&format!("full/{PERSISTENT}/LocalStorage/USD_667.bin"), "settings");
        d.put("full/Combat Logs/run.txt", "mine");
        d.put("production/Sound/shared.pck", "production's own file");
        // The player linked a folder to another drive or game: its files aren't this client's.
        let link = std::process::Command::new("cmd").arg("/c").arg("mklink").arg("/J").arg(root.join("Linked")).arg(d.0.join("production").join("Sound")).output().unwrap();
        assert!(link.status.success());
        let list = ["GameAssembly.dll", "ZenlessZoneZeroBeta_Data/StreamingAssets/Blocks/1.blk", "Linked/shared.pck", "missing.dll"];
        d.put("full/pkg_version", &list.map(|n| json!({"remoteName": n, "md5": "", "fileSize": 1}).to_string()).join("\r\n"));

        let mut last = 0;
        let done = remove_full(&root, &|| false, &mut |_, _, b| last = b).unwrap();
        assert!(done.files == 4 && done.kept && done.bytes == last && last > 15, "{done:?}");
        assert!(!locked.exists() && !root.join("ZenlessZoneZeroBeta_Data/StreamingAssets").exists() && !root.join("pkg_version").exists());
        assert!(root.join("Combat Logs/run.txt").is_file() && root.join(PERSISTENT).join("LocalStorage/USD_667.bin").is_file());
        assert_eq!(std::fs::read_to_string(d.0.join("production/Sound/shared.pck")).unwrap(), "production's own file");
        std::fs::remove_dir(root.join("Linked")).unwrap();
    }

    #[test]
    fn a_list_that_points_elsewhere_deletes_nothing() {
        let d = Dir::new("escape");
        let root = d.0.join("full");
        d.put("outside.txt", "keep");
        d.put("full/a.dll", "1");
        for bad in ["../outside.txt", r"C:\outside.txt", "/outside.txt", r"a\..\..\outside.txt", ""] {
            d.put("full/pkg_version", &format!("{}\n{}", json!({"remoteName": "a.dll"}), json!({"remoteName": bad})));
            assert!(remove_full(&root, &|| false, &mut |_, _, _| {}).unwrap_err().contains("damaged"), "{bad}");
            assert!(root.join("a.dll").is_file() && d.0.join("outside.txt").is_file());
        }
        std::fs::remove_file(root.join("pkg_version")).unwrap();
        assert!(remove_full(&root, &|| false, &mut |_, _, _| {}).unwrap_err().contains("pkg_version"));
    }
}
