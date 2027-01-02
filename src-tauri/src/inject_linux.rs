//! Windows DLL injection is unavailable on Linux; configure Wine DLL overrides in Lutris instead.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct InjectDll {
    pub path: String,
    #[serde(default = "on")]
    pub enabled: bool,
}

fn on() -> bool {
    true
}

pub fn xxmi_zzmi() -> Option<String> {
    None
}

pub fn check_dll(path: &Path) -> Result<(), String> {
    let name = path.display();
    let bytes = std::fs::read(path).map_err(|e| format!("{name} can't be read: {e}"))?;
    let pe = (bytes.len() >= 0x40 && &bytes[..2] == b"MZ")
        .then(|| u32::from_le_bytes(bytes[0x3c..0x40].try_into().unwrap()) as usize)
        .filter(|&offset| bytes.len() >= offset + 0x18 && &bytes[offset..offset + 4] == b"PE\0\0")
        .ok_or_else(|| format!("{name} isn't a Windows DLL."))?;
    let machine = u16::from_le_bytes([bytes[pe + 4], bytes[pe + 5]]);
    let characteristics = u16::from_le_bytes([bytes[pe + 22], bytes[pe + 23]]);
    if machine != 0x8664 {
        return Err(format!(
            "{name} is a 32-bit DLL. The game is 64-bit, so it needs the 64-bit version."
        ));
    }
    if characteristics & 0x2000 == 0 {
        return Err(format!("{name} is a program, not a DLL."));
    }
    Ok(())
}

pub fn retarget_3dmigoto(_dll: &Path, _image: &str) -> Option<(PathBuf, String)> {
    None
}

pub fn inject_when_started(
    _image: &str,
    _folder: &str,
    dlls: &[PathBuf],
    _timeout: Duration,
    _stop: &dyn Fn() -> bool,
) -> Vec<String> {
    if dlls.is_empty() {
        Vec::new()
    } else {
        vec!["DLL injection is unavailable on Linux. Configure DLL overrides in Lutris.".into()]
    }
}
