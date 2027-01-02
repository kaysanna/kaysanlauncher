//! Linux does not provide Windows ConPTY; Zift still runs through Wine without live screen capture.

use std::ffi::OsStr;
use std::path::Path;

pub fn run(
    _exe: &Path,
    _args: &[&OsStr],
    _cwd: &Path,
    _on_screen: impl FnMut(&[String]),
) -> Result<(i32, Vec<String>), String> {
    Err("Live console progress is unavailable on Linux; continuing without it.".into())
}
