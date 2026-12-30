//! Launcher settings, saved as JSON in the app config folder.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct GameCfg {
    /// Game folder (for games with branch folders: the first branch's).
    pub client_path: Option<String>,
    /// Game folders of the other branches, for games whose branches use different clients.
    #[serde(default)]
    pub branch_clients: HashMap<String, String>,
    pub branch: Option<String>,
    /// Branch name -> commit that was last built successfully.
    #[serde(default)]
    pub built: HashMap<String, String>,
    /// Seconds the last successful build took (paces the progress bar).
    #[serde(default)]
    pub build_secs: Option<u64>,    /// Extra DLLs loaded into the game when it starts (XXMI and the like).
    #[serde(default)]
    pub inject: Vec<crate::inject::InjectDll>,
    /// Slim game client (beta): off until the player turns it on.
    #[serde(default)]
    pub slim: bool,
    /// The production game a slim client reads from.
    #[serde(default)]
    pub production_path: Option<String>,
    /// The full client that was in use before slimming.
    #[serde(default)]
    pub full_client: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Config {
    /// Folder holding the server checkouts; `None` uses the default.
    pub install_root: Option<PathBuf>,
    /// Pull updates automatically before playing.
    #[serde(default = "yes")]
    pub auto_update: bool,
    /// Azurepro: set aside official-launcher downloads without asking each time.
    #[serde(default)]
    pub auto_set_aside: bool,
    /// Compress combat logs in place when the launcher closes.
    #[serde(default)]
    pub compress_logs: bool,
    /// The player confirmed where server files go (first-startup step).
    #[serde(default)]
    pub root_chosen: bool,
    /// The working `python.exe` found last time, tried first next time.
    #[serde(default)]
    pub python: Option<PathBuf>,
    #[serde(default)]
    pub games: HashMap<String, GameCfg>,
}

impl Default for Config {
    fn default() -> Self {
        Config { install_root: None, auto_update: true, auto_set_aside: false, compress_logs: false, root_chosen: false, python: None, games: HashMap::new() }
    }
}

impl Config {
    pub fn load(path: &Path) -> Config {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(self).unwrap()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    pub fn game(&mut self, id: &str) -> &mut GameCfg {
        self.games.entry(id.to_string()).or_default()
    }
}
