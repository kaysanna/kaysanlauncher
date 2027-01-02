//! Combat-log compression uses NTFS-specific APIs and is not available on Linux.

use crate::config::Config;
use std::path::Path;

pub fn on_exit(_cfg: &Config, _config_path: &Path, _tools: &Path) -> Result<(), String> {
    Ok(())
}

pub fn compress_from_args(_args: &[String]) -> bool {
    false
}
