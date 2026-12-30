//! Compresses combat logs in place when the launcher closes (optional, off by default).
//!
//! Uses Windows' own per-file compression (what `compact /exe:lzx` does): each file keeps
//! its name, contents and dates, and every program reads it as before. Only its size on
//! disk drops. A file that is rewritten goes back to full size and is compressed again
//! the next time the launcher closes.
//!
//! The work runs in a helper process, so the window closes at once. The helper is a copy
//! of the launcher EXE, so a launcher update can still replace the original meanwhile.

use crate::config::Config;
use crate::{games, procs};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const ARG: &str = "--compress-logs";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

/// Files this small take one disk cluster either way.
const MIN_SIZE: u64 = 4096;
/// Files written this recently may still be in use; the next close gets them.
const MIN_AGE: Duration = Duration::from_secs(120);
/// The logger ignores its own lock after this long (summarize.mjs `takeLock`).
const LOCK_AGE: Duration = Duration::from_secs(15 * 60);
/// How often to look whether the game was started or the setting turned off.
const LOOK_EVERY: Duration = Duration::from_secs(5);

/// A game folder with a Combat Logs folder in it.
struct Target {
    client: String,
    process: &'static str,
    logs: PathBuf,
}

fn targets(cfg: &Config) -> Vec<Target> {
    let mut out: Vec<Target> = Vec::new();
    for g in games::GAMES {
        let Some(c) = cfg.games.get(g.id) else { continue };
        for client in c.client_path.iter().chain(c.branch_clients.values()) {
            let logs = Path::new(client).join("Combat Logs");
            if logs.is_dir() && !out.iter().any(|t| t.logs == logs) {
                out.push(Target { client: client.clone(), process: g.process_name, logs });
            }
        }
    }
    out
}

/// The launcher is closing: start the helper if the setting is on and there are logs.
pub fn on_exit(cfg: &Config, config_path: &Path, tools: &Path) -> Result<(), String> {
    if !cfg.compress_logs || targets(cfg).is_empty() {
        return Ok(());
    }
    std::fs::create_dir_all(tools).map_err(|e| e.to_string())?;
    let helper = tools.join("KaysanLauncher-logs.exe");
    let current = std::env::current_exe().map_err(|e| e.to_string())?;
    // Windows refuses to overwrite a running EXE: a helper from an earlier close is still at it.
    if std::fs::copy(&current, &helper).is_err() {
        return Ok(());
    }
    std::process::Command::new(&helper)
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .current_dir(tools)
        .arg(ARG)
        .arg(config_path)
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Runs instead of the app when started as `--compress-logs <config.json>`.
pub fn compress_from_args(args: &[String]) -> bool {
    if args.get(1).map(String::as_str) != Some(ARG) {
        return false;
    }
    if let Some(config) = args.get(2) {
        run_in_background_mode();
        let config = Path::new(config);
        let mut done = Totals::default();
        for t in targets(&Config::load(config)) {
            compress_all(&t.logs, &mut done, &mut || wait_until_idle(config, &t));
        }
        let _ = std::fs::write(config.with_file_name("log-compression.txt"), done.to_string());
    }
    true
}

/// Lowest CPU and disk priority, so other programs come first.
fn run_in_background_mode() {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, PROCESS_MODE_BACKGROUND_BEGIN};
    unsafe {
        SetPriorityClass(GetCurrentProcess(), PROCESS_MODE_BACKGROUND_BEGIN);
    }
}

/// Wait while the game runs or the logger is finishing a battle. False once the setting is off.
fn wait_until_idle(config: &Path, t: &Target) -> bool {
    loop {
        if !Config::load(config).compress_logs {
            return false;
        }
        let summarizing = std::fs::metadata(t.logs.join(".tools").join("summarize.lock")).is_ok_and(|m| age(&m) < LOCK_AGE);
        if !summarizing && !procs::game_running(t.process, Some(&t.client)) {
            return true;
        }
        std::thread::sleep(LOOK_EVERY);
    }
}

#[derive(Default)]
struct Totals {
    files: u64,
    before: u64,
    after: u64,
    failed: u64,
    last_error: Option<String>,
}

impl std::fmt::Display for Totals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mib = |b: u64| b as f64 / (1024.0 * 1024.0);
        write!(f, "Compressed {} files: {:.1} MiB -> {:.1} MiB on disk\n", self.files, mib(self.before), mib(self.after))?;
        if let Some(e) = &self.last_error {
            write!(f, "Skipped {} files, last: {e}\n", self.failed)?;
        }
        Ok(())
    }
}

/// Compress every log under `logs` that isn't yet. `go_on` is asked every few seconds and may
/// wait; false stops.
fn compress_all(logs: &Path, done: &mut Totals, go_on: &mut dyn FnMut() -> bool) {
    if !go_on() {
        return;
    }
    let mut asked = Instant::now();
    for file in log_files(logs) {
        if asked.elapsed() >= LOOK_EVERY {
            if !go_on() {
                return;
            }
            asked = Instant::now();
        }
        match compress(&file) {
            Ok(Some((before, after))) => {
                done.files += 1;
                done.before += before;
                done.after += after;
            }
            Ok(None) => {}
            // Not an NTFS drive, or a Windows too old for this: no file here will work.
            Err(e) if matches!(e.raw_os_error(), Some(1 | 50)) => {
                done.last_error = Some(format!("{} can't be compressed on this drive: {e}", logs.display()));
                return;
            }
            Err(e) => {
                done.failed += 1;
                done.last_error = Some(format!("{}: {e}", file.display()));
            }
        }
    }
}

/// The logger's text files: in the day folders, and in .diagnostics (unsettled battles).
/// Its tools, viewers and anything else the player keeps there are left alone.
fn log_files(logs: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for e in std::fs::read_dir(logs).into_iter().flatten().flatten() {
        let name = e.file_name();
        if name == ".diagnostics" || is_day(&name.to_string_lossy()) {
            walk(&e.path(), &mut files);
        }
    }
    files
}

/// "2026-12-27"
fn is_day(name: &str) -> bool {
    name.len() == 10 && name.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() })
}

fn walk(dir: &Path, files: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        // Links are neither: they aren't followed.
        let Ok(kind) = e.file_type() else { continue };
        let path = e.path();
        if kind.is_dir() {
            walk(&path, files);
        } else if kind.is_file() && path.extension().is_some_and(|x| x.eq_ignore_ascii_case("tsv") || x.eq_ignore_ascii_case("json")) {
            files.push(path);
        }
    }
}

fn age(m: &std::fs::Metadata) -> Duration {
    m.modified().ok().and_then(|t| t.elapsed().ok()).unwrap_or_default()
}

/// Compress one file. Size on disk before and after, or None when there was nothing to do.
fn compress(path: &Path) -> std::io::Result<Option<(u64, u64)>> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
    // Values from winioctl.h and wofapi.h.
    const FSCTL_SET_EXTERNAL_BACKING: u32 = 0x9030C;
    const FSCTL_GET_EXTERNAL_BACKING: u32 = 0x90310;
    const NOT_BENEFICIAL: i32 = 344;
    // WOF_EXTERNAL_INFO { version 1, provider "file" 2 }, FILE_PROVIDER_EXTERNAL_INFO_V1 { version 1, LZX 1, flags 0 }
    const LZX: [u32; 5] = [1, 2, 1, 1, 0];

    // Not shared for writing: a file something is still writing to can't be opened.
    let f = std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE).open(path)?;
    let meta = f.metadata()?;
    if meta.file_size() <= MIN_SIZE || age(&meta) < MIN_AGE {
        return Ok(None);
    }
    let mut info = [0u32; 5];
    if control(&f, FSCTL_GET_EXTERNAL_BACKING, &[], &mut info).is_ok() {
        return Ok(None); // already compressed
    }
    let before = size_on_disk(path)?;
    match control(&f, FSCTL_SET_EXTERNAL_BACKING, &LZX, &mut []) {
        Ok(()) => Ok(Some((before, size_on_disk(path)?))),
        Err(e) if e.raw_os_error() == Some(NOT_BENEFICIAL) => Ok(None),
        Err(e) => Err(e),
    }
}

fn control(f: &std::fs::File, code: u32, input: &[u32], output: &mut [u32]) -> std::io::Result<()> {
    let mut returned = 0u32;
    let ok = unsafe {
        windows_sys::Win32::System::IO::DeviceIoControl(
            f.as_raw_handle() as _,
            code,
            input.as_ptr().cast(),
            std::mem::size_of_val(input) as u32,
            output.as_mut_ptr().cast(),
            std::mem::size_of_val(output) as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

fn size_on_disk(path: &Path) -> std::io::Result<u64> {
    use windows_sys::Win32::Foundation::{GetLastError, SetLastError};
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut high = 0u32;
    unsafe {
        SetLastError(0);
        let low = windows_sys::Win32::Storage::FileSystem::GetCompressedFileSizeW(wide.as_ptr(), &mut high);
        if low == u32::MAX && GetLastError() != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((u64::from(high) << 32) | u64::from(low))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    fn put(path: &Path, text: &str, old: bool) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        if old {
            let f = std::fs::File::options().write(true).open(path).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_secs(3600)).unwrap();
        }
    }

    #[test]
    fn compresses_finished_logs_in_place_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("kl-logs-{}", std::process::id()));
        let text = "time\tactor\tproperty\tvalue\n".repeat(20_000);
        let full = text.len() as u64;
        let logs = [r"2026-12-27\Battle 1\state.tsv", r"2026-12-27\Battle 1\combat-log.json", r".diagnostics\2026-12-27 22.03.02\battle 3\hits.tsv"];
        let others = [r"2026-12-27\Battle 1\recording.mp4", r"2026-12-27\Battle 1\combat-log.xlsx", r".tools\codenames.json", r"My notes\list.json"];
        for f in logs.iter().chain(&others) {
            put(&root.join(f), &text, true);
        }
        let fresh = root.join(r"2026-12-27\Battle 2\state.tsv");
        put(&fresh, &text, false);
        let writing = root.join(r"2026-12-27\Battle 3\state.tsv");
        put(&writing, &text, true);
        let open = std::fs::File::options().append(true).open(&writing).unwrap();
        let dates: Vec<_> = logs.iter().map(|f| std::fs::metadata(root.join(f)).unwrap().modified().unwrap()).collect();

        let mut stopped = Totals::default();
        compress_all(&root, &mut stopped, &mut || false);
        assert_eq!(stopped.files, 0, "nothing happens while told to stop");

        let mut done = Totals::default();
        compress_all(&root, &mut done, &mut || true);
        assert_eq!((done.files, done.failed), (3, 1), "{:?}", done.last_error);
        for (f, date) in logs.iter().zip(dates) {
            let p = root.join(f);
            assert!(size_on_disk(&p).unwrap() < full / 4, "{f} is still large");
            assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
            assert_eq!(std::fs::metadata(&p).unwrap().modified().unwrap(), date, "{f} changed date");
        }
        for p in others.iter().map(|f| root.join(f)).chain([fresh, writing]) {
            assert!(size_on_disk(&p).unwrap() >= full, "{} was compressed", p.display());
        }

        let mut again = Totals::default();
        compress_all(&root, &mut again, &mut || true);
        assert_eq!(again.files, 0, "compressed files are skipped");
        drop(open);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn off_by_default_and_only_day_folders_count() {
        assert!(!Config::default().compress_logs);
        assert!(!serde_json::from_str::<Config>(r#"{"install_root":null}"#).unwrap().compress_logs);
        assert!(is_day("2026-12-27"));
        assert!(!is_day("CombatLogs") && !is_day("2026-12-27 old"));
    }
}
