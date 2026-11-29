//! TC standard save: swap the supplied save in, keeping the player's own save beside it
//! under a name the server ignores, and swap back.
//!
//!   active.bin  ->  active.bin.beforetcswap20261128-221503   (player's save, kept)
//!   TC save     ->  active.bin
//!
//! Restoring puts the newest `.beforetcswap…` file back as the live save; the TC save
//! that was in use is kept as `….aftertcswap<time>` so nothing played on it is lost.

use crate::games::GameDef;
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
    /// Newest kept original save, if any (file name only).
    pub latest_backup: Option<String>,
}

fn sha(bytes: &[u8]) -> Vec<u8> {
    Sha256::digest(bytes).to_vec()
}

/// Local time as YYYYMMDD-HHMMSS.
pub fn stamp() -> String {
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;
    let t = unsafe {
        let mut t = std::mem::zeroed();
        GetLocalTime(&mut t);
        t
    };
    format!("{:04}{:02}{:02}-{:02}{:02}{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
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

pub fn status(g: &GameDef, checkout: &Path) -> SaveStatus {
    let save = checkout.join(g.save_file);
    let current = std::fs::read(&save).ok();
    SaveStatus {
        exists: current.is_some(),
        tc_active: current.map(|c| sha(&c) == sha(g.tc_save)).unwrap_or(false),
        latest_backup: backups(&save)
            .last()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())),
    }
}

/// Replace the live save with the TC save. Returns the name the old save was kept as.
pub fn apply(g: &GameDef, checkout: &Path) -> Result<String, String> {
    let save = checkout.join(g.save_file);
    let current = std::fs::read(&save)
        .map_err(|_| "There's no save yet. Launch the game and log in once, then close it and try again.".to_string())?;
    if sha(&current) == sha(g.tc_save) {
        return Err("The TC standard save is already in use.".into());
    }
    let kept = PathBuf::from(format!("{}{BEFORE}{}", save.display(), stamp()));
    std::fs::rename(&save, &kept).map_err(|e| format!("Couldn't set your save aside: {e}"))?;
    let tmp = save.with_extension("bin.tcswap-tmp");
    let write = std::fs::write(&tmp, g.tc_save).and_then(|_| std::fs::rename(&tmp, &save));
    if let Err(e) = write {
        // Put the player's save back exactly as it was.
        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::rename(&kept, &save);
        return Err(format!("Couldn't write the TC save ({e}). Your save was left unchanged."));
    }
    Ok(kept.file_name().unwrap().to_string_lossy().into_owned())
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
        assert!(apply(g, &root).is_err());

        std::fs::write(&save, b"my own progress").unwrap();
        assert!(!status(g, &root).tc_active);

        let kept = apply(g, &root).unwrap();
        assert!(kept.starts_with("USD_666.bin.beforetcswap"), "{kept}");
        assert_eq!(std::fs::read(&save).unwrap(), g.tc_save);
        assert_eq!(std::fs::read(save.parent().unwrap().join(&kept)).unwrap(), b"my own progress");
        let st = status(g, &root);
        assert!(st.tc_active && st.latest_backup.as_deref() == Some(kept.as_str()));
        // Applying twice is refused.
        assert!(apply(g, &root).is_err());

        let kept_tc = restore(g, &root).unwrap();
        assert!(kept_tc.starts_with("USD_666.bin.aftertcswap"), "{kept_tc}");
        assert_eq!(std::fs::read(&save).unwrap(), b"my own progress");
        assert_eq!(std::fs::read(save.parent().unwrap().join(&kept_tc)).unwrap(), g.tc_save);
        assert!(status(g, &root).latest_backup.is_none());

        let _ = std::fs::remove_dir_all(&root);
    }
}
