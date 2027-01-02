//! TC standard save: swap the supplied save in, keeping the player's own save beside it
//! under a name the server ignores, and swap back.
//!
//!   active.bin  ->  active.bin.beforetcswap20261128-221503   (player's save, kept)
//!   TC save     ->  active.bin
//!
//! Restoring puts the newest `.beforetcswap…` file back as the live save; the TC save
//! that was in use is kept as `….aftertcswap<time>` so nothing played on it is lost.

use crate::games::{GameDef, TcSave};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const BEFORE: &str = ".beforetcswap";
const AFTER: &str = ".aftertcswap";

#[derive(Serialize, Clone, Default)]
pub struct SaveStatus {
    /// The live save exists (the game has been launched and logged into once).
    pub exists: bool,
    /// The live save is the unmodified TC standard save.
    pub tc_active: bool,
    /// The live save is an unmodified earlier version of the TC standard save.
    pub tc_outdated: bool,
    /// Newest kept original save, if any (file name only).
    pub latest_backup: Option<String>,
}

fn sha(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// Local time as YYYYMMDD-HHMMSS.
pub fn stamp() -> String {
    #[cfg(windows)]
    {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("date")
            .arg("+%Y%m%d-%H%M%S")
            .output()
            .ok()
            .filter(|out| out.status.success())
            .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("unix-{}", std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs()))
    }
}

fn backups(save: &Path) -> Vec<PathBuf> {
    let (Some(dir), Some(name)) = (save.parent(), save.file_name().and_then(|n| n.to_str())) else {
        return Vec::new();
    };
    let prefix = format!("{name}{BEFORE}").to_ascii_lowercase();
    let mut list: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.file_name()
                            .and_then(|n| n.to_str())
                            .map(|n| n.to_ascii_lowercase().starts_with(&prefix))
                            .unwrap_or(false)
                })
                .collect()
        })
        .unwrap_or_default();
    // The timestamp sorts lexically, so the last one is the newest.
    list.sort();
    list
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// An unmodified earlier TC standard save (nothing of the player's is in it).
fn is_previous_tc(tc: TcSave, bytes: &[u8]) -> bool {
    let h = hex(&sha(bytes));
    tc.previous.iter().any(|p| p.eq_ignore_ascii_case(&h))
}

pub fn status(g: &GameDef, tc: TcSave, checkout: &Path) -> SaveStatus {
    let save = checkout.join(g.save_file);
    let current = std::fs::read(&save).ok();
    SaveStatus {
        exists: current.is_some(),
        tc_outdated: current.as_deref().map(|c| is_previous_tc(tc, c)).unwrap_or(false),
        tc_active: current.map(|c| sha(&c) == sha(tc.bytes)).unwrap_or(false),
        latest_backup: backups(&save)
            .last()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())),
    }
}

pub enum Applied {
    /// The player's save was set aside under this name.
    Kept(String),
    /// An earlier, unmodified TC save was replaced by the current one in place; the
    /// player's own save stays set aside, so swapping back still returns to it.
    Upgraded,
}

/// Replace the live save with the TC save.
pub fn apply(g: &GameDef, tc: TcSave, checkout: &Path) -> Result<Applied, String> {
    let save = checkout.join(g.save_file);
    let current = std::fs::read(&save)
        .map_err(|_| "There's no save yet. Launch the game and log in once, then close it and try again.".to_string())?;
    if sha(&current) == sha(tc.bytes) {
        return Err("The TC standard save is already in use.".into());
    }
    if is_previous_tc(tc, &current) {
        let tmp = save.with_extension("bin.tcswap-tmp");
        std::fs::write(&tmp, tc.bytes).and_then(|_| std::fs::rename(&tmp, &save)).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Couldn't update the TC save ({e}). The save in use wasn't changed.")
        })?;
        return Ok(Applied::Upgraded);
    }
    let kept = PathBuf::from(format!("{}{BEFORE}{}", save.display(), stamp()));
    std::fs::rename(&save, &kept).map_err(|e| format!("Couldn't set your save aside: {e}"))?;
    let tmp = save.with_extension("bin.tcswap-tmp");
    let write = std::fs::write(&tmp, tc.bytes).and_then(|_| std::fs::rename(&tmp, &save));
    if let Err(e) = write {
        // Put the player's save back exactly as it was.
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::rename(&kept, &save);
        return Err(format!("Couldn't write the TC save ({e}). Your save was left unchanged."));
    }
    Ok(Applied::Kept(kept.file_name().unwrap().to_string_lossy().into_owned()))
}

/// Put the newest kept original save back. Returns the name the TC save was kept as.
pub fn restore(g: &GameDef, checkout: &Path) -> Result<String, String> {
    let save = checkout.join(g.save_file);
    let latest = backups(&save).pop().ok_or("There's no original save to swap back to.")?;
    let kept_tc = PathBuf::from(format!("{}{AFTER}{}", save.display(), stamp()));
    if save.exists() {
        std::fs::rename(&save, &kept_tc).map_err(|e| format!("Couldn't set the TC save aside: {e}"))?;
    }
    if let Err(e) = std::fs::rename(&latest, &save) {
        let _ = std::fs::rename(&kept_tc, &save);
        return Err(format!("Couldn't restore your save ({e}). Nothing was changed."));
    }
    Ok(kept_tc.file_name().unwrap().to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> &'static GameDef {
        crate::games::find("kaysanrooms").unwrap()
    }

    #[test]
    fn swap_and_restore_round_trip() {
        let root = std::env::temp_dir().join(format!("tcsave-test-{}", std::process::id()));
        let g = game();
        let save = root.join(g.save_file);
        std::fs::create_dir_all(save.parent().unwrap()).unwrap();

        // No save yet: refused.
        assert!(apply(g, g.tc, &root).is_err());

        std::fs::write(&save, b"my own progress").unwrap();
        assert!(!status(g, g.tc, &root).tc_active);

        let Applied::Kept(kept) = apply(g, g.tc, &root).unwrap() else { panic!("own save must be set aside") };
        assert!(kept.starts_with("USD_666.bin.beforetcswap"), "{kept}");
        assert_eq!(std::fs::read(&save).unwrap(), g.tc.bytes);
        assert_eq!(std::fs::read(save.parent().unwrap().join(&kept)).unwrap(), b"my own progress");
        let st = status(g, g.tc, &root);
        assert!(st.tc_active && st.latest_backup.as_deref() == Some(kept.as_str()));
        // Applying twice is refused.
        assert!(apply(g, g.tc, &root).is_err());

        let kept_tc = restore(g, &root).unwrap();
        assert!(kept_tc.starts_with("USD_666.bin.aftertcswap"), "{kept_tc}");
        assert_eq!(std::fs::read(&save).unwrap(), b"my own progress");
        assert_eq!(std::fs::read(save.parent().unwrap().join(&kept_tc)).unwrap(), g.tc.bytes);
        assert!(status(g, g.tc, &root).latest_backup.is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The pre-Cecilia TC save, built in only for this test.
    const PREVIOUS_TC: &[u8] = include_bytes!("../tests/tc-kaysanrooms-0.1.10.bin");

    #[test]
    fn an_older_tc_save_is_upgraded_in_place() {
        let g = game();
        assert!(is_previous_tc(g.tc, PREVIOUS_TC), "the shipped fingerprint matches the 0.1.10 TC save");
        assert!(!is_previous_tc(g.tc, g.tc.bytes) && !is_previous_tc(g.tc, b"my own progress"));

        let root = std::env::temp_dir().join(format!("tcsave-upgrade-{}", std::process::id()));
        let save = root.join(g.save_file);
        std::fs::create_dir_all(save.parent().unwrap()).unwrap();
        // The player swapped the old TC save in on 0.1.10.
        std::fs::write(&save, b"my own progress").unwrap();
        std::fs::write(save.parent().unwrap().join("USD_666.bin.beforetcswap20261128-221503"), b"my own progress").unwrap();
        std::fs::write(&save, PREVIOUS_TC).unwrap();
        let st = status(g, g.tc, &root);
        assert!(st.tc_outdated && !st.tc_active);

        // Using the TC save again replaces it in place; no new backup appears.
        assert!(matches!(apply(g, g.tc, &root).unwrap(), Applied::Upgraded));
        assert_eq!(std::fs::read(&save).unwrap(), g.tc.bytes);
        let st = status(g, g.tc, &root);
        assert!(st.tc_active && !st.tc_outdated);
        assert_eq!(st.latest_backup.as_deref(), Some("USD_666.bin.beforetcswap20261128-221503"));

        // Swapping back returns the player's own save, not the old TC save.
        restore(g, &root).unwrap();
        assert_eq!(std::fs::read(&save).unwrap(), b"my own progress");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn azurepro_1_1_has_its_own_tc_save() {
        let az = crate::games::find("azurepro").unwrap();
        let (main, beta) = (az.tc_for("main"), az.tc_for("client-1.1"));
        assert_eq!(sha(main.bytes), sha(az.tc.bytes));
        assert_ne!(sha(main.bytes), sha(beta.bytes));
        for tc in [main, beta] {
            assert_eq!(&tc.bytes[..8], b"AZUPSAVE");
        }
        let has = |b: &[u8], s: &[u8]| b.windows(s.len()).any(|w| w == s);
        assert!(has(beta.bytes, b"DINGXIANG") && has(beta.bytes, b"KUI MO"));
        assert!(!has(main.bytes, b"DINGXIANG"));

        // Main's TC save used on 1.1 before it had its own counts as outdated there only.
        let root = std::env::temp_dir().join(format!("tcsave-branch-{}", std::process::id()));
        let save = root.join(az.save_file);
        std::fs::create_dir_all(save.parent().unwrap()).unwrap();
        std::fs::write(&save, main.bytes).unwrap();
        assert!(status(az, main, &root).tc_active && !status(az, main, &root).tc_outdated);
        assert!(status(az, beta, &root).tc_outdated && !status(az, beta, &root).tc_active);
        assert!(matches!(apply(az, beta, &root).unwrap(), Applied::Upgraded));
        assert_eq!(std::fs::read(&save).unwrap(), beta.bytes);

        // A player's own 1.1 save is set aside and comes back.
        std::fs::write(&save, b"my own progress").unwrap();
        assert!(matches!(apply(az, beta, &root).unwrap(), Applied::Kept(_)));
        assert_eq!(std::fs::read(&save).unwrap(), beta.bytes);
        restore(az, &root).unwrap();
        assert_eq!(std::fs::read(&save).unwrap(), b"my own progress");
        let _ = std::fs::remove_dir_all(&root);
    }
}
